//! The two tasks of a radio with an access point alone, and an application beside them: each is polled when
//! its own waker was woken and never else, so a wake that nobody gives shows as a rest that does not end.
//!
//! The level is over the model port, whose air the test's clients speak on.

use core::cell::{Cell, RefCell};
use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::pin::{Pin, pin};
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, Waker};
use std::sync::Arc;
use std::task::Wake;

use oer_portable_crypto_contracts_engine::curve::{Completion, Question};
use oer_portable_crypto_software_curve as curve;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_hand_over::{AtomicWaker, Circulating, Circulation, Grant};
use oer_portable_memory_placement::{Ground, Next, Once, Own, Right, Rights, own_series};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, NonZeroDuration};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{Install, PhyRate, PortPools, RxMeta};
use oer_protocols_ieee80211_core_arbiter::ArbiterPolicy;
use oer_protocols_ieee80211_core_controller::access_point::{AccessPointRefusal, Started};
use oer_protocols_ieee80211_core_controller::clients::Clients;
use oer_protocols_ieee80211_core_controller::retry::Attempts;
use oer_protocols_ieee80211_core_datapath::engine::{
    BSS_COMMANDS, BssEndWord, BssTickets, BssWord, ClientEndWord, ClientWord, EngineOfAccessPoint,
    FragmentContext, FrameEnd, InterfacePolicy, QueryWord, ReceivePolicy, Turn, WatchWord, Watched,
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
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::access_point::{self, LaneTickets, OfClient};
use oer_protocols_ieee80211_runtime::access_point_alone::{
    self, ArbiterOf, AtRest, Book, Composed, ControllerOf, Desk, Ends, ExchangesAtOnce, Grounds,
    Lent, MachineOf as ApMachineOf, NetworkStands, Policies, Program,
};
use oer_protocols_ieee80211_runtime::data::{self, Came};
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::{self, Around, Between, Up};
use oer_protocols_ieee80211_runtime::program::{RadioStop, RadioStopDesk};
use oer_protocols_ieee80211_runtime::{radio, secret};
use oer_protocols_ieee80211_testing_model::engines::software;
use oer_protocols_ieee80211_testing_model::{
    AccessPointModel, Anomaly, MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS,
    MODEL_TX_BYTES, ModelBlock, ModelCaps, ModelLent, ModelMeta, ModelPort,
};
use oer_protocols_ieee80211_testing_radios::both::{
    ACCESS_POINT, CLIENTS, OWN_ON, OWN_SSID, access_point_configuration, channels,
};
use oer_protocols_ieee80211_testing_radios::engine::{MSDU, Nobody};
use oer_protocols_ieee80211_testing_radios::network::{client, credential};
use oer_protocols_ieee80211_testing_radios::own::PEERS;
use oer_protocols_ieee80211_testing_radios::stand::{
    Draws, PortOn, STEADY, UNITS, WINDOW, channel, leaked, ms, port_on, retry,
};
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_ieee80211_wire::security::LinkSecurity;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
use oer_protocols_radio_contracts_installation::branded;

own_series! { Lives; Halted; Failed; Untouched; Secured; Felled; }
type OfRadio<T> = Right<Own<T>>;
type OfBss<T> = Right<Next<Own<T>>>;
type OfClients<T> = Right<Next<Next<Own<T>>>>;
type OfQueries<T> = Right<Next<Next<Next<Own<T>>>>>;
type OfWatches<T> = Right<Next<Next<Next<Next<Own<T>>>>>>;
type OfUnits<T> = Right<Next<Next<Next<Next<Next<Own<T>>>>>>>;

type Port<'id> = ModelPort<'id, AccessPointModel<CLIENTS>, MODEL_PLACES, Frame, TxList<PEERS>>;
type Tickets<T> = LaneTickets<OfBss<T>, OfClients<T>, OfQueries<T>, OfWatches<T>, CLIENTS>;
type DataEngine<'e, 'id, T> = EngineOfAccessPoint<
    'e,
    'id,
    Port<'id>,
    OneRate,
    PEERS,
    CLIENTS,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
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
#[derive(Default)]
struct World {
    /// What the clients said and the port did not hear yet.
    says: RefCell<Vec<Vec<u8>>>,
    /// What went, but for beacons: the first octet, and the last of whom it was for.
    went: RefCell<Vec<(u8, u8)>>,
    /// Whether the MAC fails next.
    fails: Cell<bool>,
    /// How many installations ended.
    over: Cell<usize>,
}

struct Radio<'p, T> {
    lane: radio::RadioEnd<'p, OfRadio<T>, PortOn>,
    access_point: access_point::RadioEnd<
        'p,
        OfBss<T>,
        OfClients<T>,
        OfQueries<T>,
        OfWatches<T>,
        ModelBlock,
        ModelCaps,
        CLIENTS,
    >,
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
        mut access_point,
        mut up,
    } = level;
    for installation in 0.. {
        up.take_read();
        assert!(up.desk().is_whole(), "it begins with every ticket");
        let (lane, access_point, up) = (&mut lane, &mut access_point, &mut up);
        let installed = pin!(branded::<PortPools<AccessPointModel<CLIENTS>>, _>(
            async move |mint, _grant| {
                let install: Install<'_, _> = mint.into_pools();
                // The access point has its blocks for the program's life, four of this port's too.
                let mut port = Port::new(install.key, port_on(1)).behind(installation, 4);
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
                    (
                        IndividualAddress::new(Eui48::new(ACCESS_POINT)).unwrap(),
                        InterfacePolicy {
                            bss: BssData::unknown(),
                            rts: RtsThreshold::Off,
                            agreements: BankShare::new(u8::try_from(MODEL_AGREEMENTS).unwrap()),
                            rates: PhyRate::Legacy(LegacyRate::Ofdm24M),
                        },
                    ),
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
                        access_point,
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
                            access_point,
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
                    for frame in went.iter().flat_map(|publication| &publication.frames) {
                        if frame[0] != BEACON {
                            world.went.borrow_mut().push((frame[0], frame[9]));
                        }
                    }
                    if world.fails.take() {
                        port.raise(Anomaly::MacFatal);
                        continue;
                    }
                    let says = world.says.take();
                    for frame in &says {
                        port.land(frame, RxMeta::unavailable(channel(OWN_ON)));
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

const BEACON: u8 = 0x80;

/// Answer each question for what is under the port, and count them.
async fn under_the_port(mut asked: Answering<'_, Down, ()>, downs: &Cell<usize>) {
    loop {
        asked.next().await.give(());
        downs.set(downs.get() + 1);
    }
}

/// The owner of the curve's engine.
async fn the_curve<A>(mut asked: Answering<'_, Question<A>, Completion<A>>) {
    loop {
        let reply = asked.next().await;
        let ended = reply.look(|question| curve::run(question.operation()));
        reply.answer(|question| (question.answered(ended), ()));
    }
}

type MachineIn = ApMachineOf<'static, 'static, Model<Lives>, CLIENTS, 1>;
type ControllerIn = ControllerOf<'static, 'static, 'static, 'static, Model<Lives>, CLIENTS, 1>;

/// What a script has of the test beside its questions.
struct Beside<'w> {
    world: &'w World,
    level: &'w AtomicWaker,
    clock: &'w VirtualClock,
}

impl Beside<'_> {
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

/// The application's ends: the access point's, and the radio's.
struct Asks<'d, 't, const CLIENTS: usize> {
    network: Asking<'d, ApProfile<CLIENTS>, access_point_alone::Named<CLIENTS>>,
    serve: Asking<'d, (), access_point_alone::ServeEnd>,
    halt: Asking<'d, (), ()>,
    stop: RadioStop<'d>,
    standing: Asking<'d, (), NetworkStands>,
    clients: Asking<'d, &'t mut Clients<CLIENTS>, &'t mut Clients<CLIENTS>>,
}

/// Run `script` as the application of a radio whose level is `by`: how many installations ended, and how often all
/// under the port went down.
fn access_point_of<T: Once>(
    by: By,
    script: impl for<'d, 't> AsyncFnOnce(Asks<'d, 't, CLIENTS>, Beside<'_>, &'t mut Clients<CLIENTS>),
) -> (usize, usize) {
    let radio_lane = &mut radio::RadioLane::<OfRadio<T>, PortOn>::new();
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
    let (table, stop) = (&mut Desk::new(), &mut RadioStopDesk::new());
    let permits = &mut MaybeUninit::uninit();
    let (curve, down) = (&mut Exchange::new(), &mut Exchange::new());
    let (of_radio, rights) = Rights::<Own<T>>::of_one_test().next();
    let (of_bss, rights) = rights.next();
    let (of_clients, rights) = rights.next();
    let (of_queries, rights) = rights.next();
    let (of_watches, rights) = rights.next();
    let (of_units, _) = rights.next();
    let radio = radio_lane.split(Grant::of(of_radio));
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
    let (mut secrets, mut token) = (secret::Desk::new(), Exchange::new());
    let (secrets, token) = (&mut secrets, &mut token);
    let (asks, mut answers) = table.split();
    let (stop, mut stops) = stop.split();
    let asks = Asks {
        network: asks.network,
        serve: asks.serve,
        halt: asks.halt,
        stop,
        standing: asks.standing,
        clients: asks.clients,
    };
    let (ask_curve, asked_curve) = curve.split();
    let (ask_down, asked_down) = down.split();
    let (_asker, secret_answers) = secrets.split();
    let (ask_token, _token) = token.split();

    let clock = VirtualClock::new();
    let (level_told, controller_told) = (AtomicWaker::new(), AtomicWaker::new());
    let (world, downs) = (World::default(), Cell::new(0));
    {
        let level = pin!(data_level(
            Radio {
                lane: radio::RadioEnd {
                    commands: radio.receive,
                    ends: radio.raise,
                },
                access_point: access_point::RadioEnd {
                    bss,
                    clients,
                    queries,
                    watches,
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
        let [_, _, own] = channels();
        let policies = Policies {
            arbiter: policy
                .beside(BeaconInterval::new(TimeUnits::new(100)).unwrap())
                .unwrap(),
            retry: Box::leak(Box::new(retry(Attempts::AtMost(NonZeroU16::MIN)))),
            on: own,
            radio: &STEADY,
        };
        // No size of them hangs on the test's name.
        let grounds = (
            &mut Ground::<{ size_of::<ArbiterOf<'static, Model<Lives>>>() }>::new(),
            &mut Ground::<{ size_of::<MachineIn>() }>::new(),
            &mut Ground::<{ size_of::<ControllerIn>() }>::new(),
        );
        let (making, book) = (
            Box::leak(Box::new(MaybeUninit::uninit())),
            Box::leak(Box::new(MaybeUninit::<Book<_>>::uninit())),
        );
        let controller = pin!(async {
            match access_point_alone::serve(
                Program::<Model<T>, PEERS, CLIENTS, UNITS> {
                    ends: &mut Ends {
                        radio: radio::ControllerEnd {
                            commands: radio.send,
                            ends: radio.take,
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
                        access_point: AccessPointPermits::place(
                            permits,
                            BssPermits {
                                tickets: BssTickets::of(bss_tickets),
                                blocks: core::array::from_fn(|_| ModelBlock::of_nobody()),
                                bss: leaked(),
                                key: leaked(),
                                curve: ask_curve,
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
                    answers: &mut answers,
                    stop: &mut stops,
                    secrets: (secret_answers, ask_token),
                    making,
                    book,
                    rounds: RoundsATurn::new(NonZeroU16::new(16).unwrap()),
                    down: Down,
                },
                Grounds {
                    arbiter: grounds.0,
                    machine: grounds.1,
                    controller: grounds.2,
                },
                (|| access_point_configuration(ACCESS_POINT, 0), &policies),
                Lent {
                    engines: &mut software(),
                    random: &mut Draws::Same,
                    drops: &mut (),
                },
                (&controller_told, &level_told),
                &&clock,
                ExchangesAtOnce::<1>,
            )
            .await {}
        });
        let under = pin!(under_the_port(asked_down, &downs));
        let curve = pin!(the_curve(asked_curve));
        let beside = Beside {
            world: &world,
            level: &level_told,
            clock: &clock,
        };
        let script = pin!(script(asks, beside, &mut place));
        runs(&clock, &mut [script, level, controller, under, curve]);
    }
    (world.over.get(), downs.get())
}

fn profile() -> ApProfile<CLIENTS> {
    ApProfile {
        ssid: Ssid::new(OWN_SSID).unwrap(),
        security: ApSecurity::Open,
        dtim_period: DtimPeriod::new(1).unwrap(),
        limit: ApClientLimit::ALL,
    }
}

/// The last octets of the addresses of those in the table.
fn who(clients: &Clients<CLIENTS>) -> Vec<u8> {
    let addresses = clients.iter().map(|one| one.address.get().octets());
    addresses.map(|[.., last]| last).collect()
}

/// Ask by an end of `asks` and put it back.
macro_rules! asked {
    ($asks:ident . $end:ident, $question:expr) => {{
        let (came, end) = $asks.$end.ask($question).answered().await;
        $asks.$end = end;
        came.expect("the task lives")
    }};
}

/// Twice from a named network to all under the port taken down: it serves, a client comes and goes, another stays to the
/// network's end, and the table of the clients says each as it is asked, in the asker's own place.
#[test]
fn a_network_serves_its_clients_and_a_second_start_is_as_the_first() {
    let over = access_point_of::<Lives>(By::Test, async |mut asks, beside, mut place| {
        for run in 0..2_u32 {
            let refused = asked!(asks.serve, ());
            assert_eq!(
                refused,
                Err(AccessPointRefusal::NoNetwork),
                "the last one's is forgotten"
            );
            assert!(asked!(asks.network, profile()).is_ok());
            assert_eq!(asked!(asks.serve, ()), Ok(Started::Serves(channel(OWN_ON))));
            assert_eq!(
                asked!(asks.standing, ()),
                NetworkStands::Serves(channel(OWN_ON))
            );
            // One that runs keeps its name.
            assert!(asked!(asks.network, profile()).is_err());

            beside.joins(3).await;
            beside.joins(4).await;
            place = asked!(asks.clients, place);
            assert_eq!(who(place), [3, 4]);
            assert_eq!(place.passed(), (2 + 2 * run, 2 * run));
            assert!(place.iter().all(|one| one.security == LinkSecurity::Open));
            // Nothing changed since, so the next question waits for what does.
            let asked = asks.clients.ask(place);
            beside.says(client::data(3)).await;
            let asked = asked.try_answered().err().expect("nobody came or went");
            beside.says(client::leaves(3)).await;
            let (came, end) = asked.answered().await;
            (place, asks.clients) = (came.expect("the task lives"), end);
            assert_eq!(who(place), [4]);

            beside.world.went.borrow_mut().clear();
            asked!(asks.halt, ());
            let farewell = beside.world.went.borrow().contains(&(0xc0, 4));
            assert!(
                farewell,
                "the one that is left is told: {:?}",
                beside.world.went.borrow()
            );
            assert_eq!(asked!(asks.standing, ()), NetworkStands::None);
            place = asked!(asks.clients, place);
            assert_eq!(who(place), []);
            assert_eq!(place.passed(), (2 + 2 * run, 2 + 2 * run));

            // It serves again by the same name, until all of it stops.
            assert!(matches!(asked!(asks.serve, ()), Ok(Started::Serves(_))));
            asked!(asks.stop, ());
            assert_eq!(asked!(asks.standing, ()), NetworkStands::None);
        }
    });
    assert_eq!(over, (2, 2));
}

/// A halt takes the place of a Start that is out, and whoever asked for that hears so.
#[test]
fn a_halt_ends_a_start_that_is_out() {
    access_point_of::<Halted>(By::Test, async |mut asks, _, _| {
        assert!(asked!(asks.network, profile()).is_ok());
        let serve = asks.serve.ask(());
        // The others have a turn each: the Start is taken, and the radio is on its way.
        let mut had = false;
        poll_fn(|cx| {
            if core::mem::replace(&mut had, true) {
                return Poll::Ready(());
            }
            cx.waker().wake_by_ref();
            Poll::Pending
        })
        .await;
        let (halted, _) = asks.halt.ask(()).answered().await;
        assert_eq!(halted, Ok(()));
        let (came, _) = serve.answered().await;
        assert_eq!(came, Ok(Ok(Started::Replaced)));
    });
}

/// A run that ends by itself has told nobody, and its clients are gone from the table all the same.
#[test]
fn the_clients_of_a_radio_that_failed_are_gone() {
    access_point_of::<Failed>(By::Test, async |mut asks, beside, mut place| {
        for run in 0..2 {
            assert!(asked!(asks.network, profile()).is_ok());
            assert!(matches!(asked!(asks.serve, ()), Ok(Started::Serves(_))));
            beside.joins(3).await;
            place = asked!(asks.clients, place);
            assert_eq!(who(place), [3]);
            assert!(matches!(
                asked!(asks.standing, ()),
                NetworkStands::Serves(_)
            ));
            beside.world.fails.set(true);
            beside.level.wake();
            let stands = asked!(asks.standing, ());
            assert!(matches!(stands, NetworkStands::GivenUp(_)), "{stands:?}");
            place = asked!(asks.clients, place);
            assert_eq!((who(place), place.passed()), (vec![], (1 + run, 1 + run)));
        }
    });
}

/// The product's own loop starts, serves and stops, by its wakes alone.
#[test]
fn the_loop_of_the_level_serves_an_access_point() {
    let over = access_point_of::<Untouched>(By::Product, async |mut asks, beside, _| {
        for _ in 0..3 {
            assert!(asked!(asks.network, profile()).is_ok());
            assert!(matches!(asked!(asks.serve, ()), Ok(Started::Serves(_))));
            let later = beside.clock.now().saturating_add(ms(250));
            beside.clock.wait_until(later).await;
            asked!(asks.stop, ());
        }
    });
    assert_eq!(over, (3, 3));
}

/// The first Commit of the program's life is answered though nothing else wakes the controller, and so is the next.
#[test]
fn the_first_commit_is_answered_as_the_next_is() {
    access_point_of::<Secured>(By::Test, async |mut asks, beside, _| {
        let network = ApProfile {
            security: ApSecurity::Wpa3 {
                credential: credential(),
                transition: PersonalTransition::Unsaid,
            },
            ..profile()
        };
        assert!(asked!(asks.network, network).is_ok());
        assert!(asked!(asks.serve, ()).is_ok());
        for from in [3, 4] {
            beside.says(client::commits(from)).await;
        }
        let went = beside.world.went.borrow().clone();
        assert_eq!(went, [(0xb0, 3), (0xb0, 4)]);
        let _ = asks.stop.ask(()).answered().await;
    });
}

/// What is under the port goes down in the moment in which the stop is asked.
#[test]
fn a_stop_ends_with_no_time_between() {
    access_point_of::<Felled>(By::Test, async |mut asks, beside, _| {
        assert!(asked!(asks.network, profile()).is_ok());
        assert!(asked!(asks.serve, ()).is_ok());
        let then = beside.clock.now();
        let _ = asks.stop.ask(()).answered().await;
        assert_eq!(beside.clock.now(), then);
    });
}
