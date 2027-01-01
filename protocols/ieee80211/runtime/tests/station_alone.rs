//! The two tasks of a radio with a station alone, and an application beside them: each is polled when
//! its own waker was woken and never else, so a wake that nobody gives shows as a rest that does not end.
//!
//! The level is over the model port, with the open network of the radios' tests on its air.

use core::cell::{Cell, RefCell};
use core::future::poll_fn;
use core::mem::MaybeUninit;
use core::num::NonZeroU16;
use core::pin::{Pin, pin};
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, Waker};
use oer_protocols_ieee80211_testing_model::engines::software;
use std::sync::Arc;
use std::task::Wake;

use oer_portable_crypto_contracts_engine::curve::{Completion, Engine, Operation};
use oer_portable_memory_hand_over::exchange::{self, Answering, Exchange};
use oer_portable_memory_hand_over::{AtomicWaker, Circulating, Circulation, Grant, QueueNotify};
use oer_portable_memory_placement::{Ground, Next, Once, Own, Right, Rights, own_series};
use oer_portable_time_contracts_clock::{Clock as _, Timer as _};
use oer_portable_time_model::VirtualClock;
use oer_portable_time_values::{Duration, Instant, NonZeroDuration};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_contracts_lower_mac::{
    Install, PhyRate, PortPools, RxMeta, Signal, StationChannel,
};
use oer_protocols_ieee80211_core_arbiter::ArbiterPolicy;
use oer_protocols_ieee80211_core_controller::retry::Attempts;
use oer_protocols_ieee80211_core_controller::station::{Connected, StationPolicy, StationRefusal};
use oer_protocols_ieee80211_core_datapath::engine::{
    EngineOfStation, FragmentContext, InterfacePolicy, Peer, ReceivePolicy, StationTickets, Turn,
};
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_datapath::lent::LentData;
use oer_protocols_ieee80211_core_datapath::network::{
    self, First, Gives, GivesPlaces, GrantWay, LendsUnit, NoWay, OnItsOwnHart, Receives, Room,
    Sends, TakesNone,
};
use oer_protocols_ieee80211_core_datapath::plane::BssData;
use oer_protocols_ieee80211_core_datapath::queues::{QueueSet, TxList};
use oer_protocols_ieee80211_core_datapath::record::Frame;
use oer_protocols_ieee80211_core_installation::keeper::{Keeper, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::Mover;
use oer_protocols_ieee80211_core_roles_sta::machine::GroupCapacity;
use oer_protocols_ieee80211_core_security_rsn::{NetworkName, Passphrase, RoundsATurn};
use oer_protocols_ieee80211_core_upper_mac::block_ack::BankShare;
use oer_protocols_ieee80211_core_upper_mac::protection::RtsThreshold;
use oer_protocols_ieee80211_core_upper_mac::rate_control::OneRate;
use oer_protocols_ieee80211_runtime::curve;
use oer_protocols_ieee80211_runtime::data::{self, Came, NetworkReady, NetworkWake};
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits, UnitLane};
use oer_protocols_ieee80211_runtime::installation::MachineOf;
use oer_protocols_ieee80211_runtime::level::{self, Around, Between, Up};
use oer_protocols_ieee80211_runtime::program::{RadioStop, RadioStopDesk};
use oer_protocols_ieee80211_runtime::radio;
use oer_protocols_ieee80211_runtime::secret::{self, Asker, Password, Secret};
use oer_protocols_ieee80211_runtime::station;
use oer_protocols_ieee80211_runtime::station_alone::application::{
    self, ArbiterOf, AtRest, Composed, ControllerOf, Desk, Ends, Grounds, Lent, LinkStands,
    Policies, Program,
};
use oer_protocols_ieee80211_testing_model::{
    MODEL_AGREEMENTS, MODEL_GROUPS, MODEL_PLACES, MODEL_TX_BUFFERS, MODEL_TX_BYTES, ModelBlock,
    ModelCaps, ModelLent, ModelMeta, ModelPort, ModelRoom, Programmed, StationModel,
};
use oer_protocols_ieee80211_testing_radios::engine::{MSDU, Nobody};
use oer_protocols_ieee80211_testing_radios::network::{Air, BSSID, NETWORK_ON, Network, OWN};
use oer_protocols_ieee80211_testing_radios::stand::{
    BEHIND_A_LINK, Draws, FOREVER, PortOn, STEADY, UNITS, WINDOW, channel, configuration, leaked,
    ms, port_on, profile, retry,
};
use oer_protocols_ieee80211_wire::phy::LegacyRate;
use oer_protocols_radio_contracts_installation::branded;

own_series! { Keeping; Linked; Alone; Stopped; Secrets; Asking; Grown; Secured; Felled; Idle; }
type OfRadio<T> = Right<Own<T>>;
type OfStation<T> = Right<Next<Own<T>>>;
type OfUnits<T> = Right<Next<Next<Own<T>>>>;

type On = StationChannel<ModelCaps>;
type Port<'id> = ModelPort<'id, StationModel, MODEL_PLACES, Frame, TxList<1>>;
type DataEngine<'e, 'id, T> = EngineOfStation<
    'e,
    'id,
    Port<'id>,
    OneRate,
    8,
    MODEL_GROUPS,
    MODEL_AGREEMENTS,
    MSDU,
    MODEL_TX_BYTES,
    MODEL_TX_BUFFERS,
    MODEL_PLACES,
    WINDOW,
    station::StationTicket<OfStation<T>>,
>;
type RadioLane<T> = radio::RadioLane<OfRadio<T>, PortOn>;
type StationLane = Circulation<
    oer_protocols_ieee80211_core_datapath::engine::StationWord<ModelBlock, ModelCaps>,
    oer_protocols_ieee80211_core_datapath::engine::EndWord<ModelBlock, ModelCaps>,
    { oer_protocols_ieee80211_core_datapath::engine::STATION_COMMANDS },
>;

/// The types of a radio over the model.
struct Model<T>(core::marker::PhantomData<T>);
impl<T: Once> Composed for Model<T> {
    type Channel = On;
    type Block = ModelBlock;
    type Unit = ModelLent;
    type Meta = ModelMeta;
    type Down = Down;
    type OfRadio = OfRadio<T>;
    type OfStation = OfStation<T>;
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

/// What one installation of the data's level showed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Shown {
    /// The frames that went, by their first octet.
    went: Vec<u8>,
    /// The channels that the port was tuned to.
    tuned: Vec<u8>,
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

/// The network behind the station: it sends nothing, and keeps each unit that it is lent until somebody lets
/// go of it, which wakes nobody.
struct Keeps<'k> {
    units: &'k RefCell<Vec<LentData<ModelLent, 1>>>,
    /// Raised as its room grew, until a receive round begins.
    room: &'k Cell<Signal>,
}

impl Receives<ModelLent, 1> for Keeps<'_> {
    fn round_begins(&mut self) {
        self.room.set(Signal::Quiet);
    }
    type Cell<'n>
        = &'n mut Self
    where
        Self: 'n;
    type Places<'n>
        = TakesNone
    where
        Self: 'n;

    fn room(&self, _: Peer<1>) -> Room {
        Room::Some
    }
    fn give(&mut self, _: Peer<1>, _: First, _: NonZeroU16) -> Gives<&mut Self, TakesNone> {
        Gives::Cell(self)
    }
    fn places(&mut self, _: Peer<1>, _: NonZeroU16) -> GivesPlaces<TakesNone> {
        GivesPlaces::NoneYet
    }
}

impl LendsUnit<ModelLent, 1> for &mut Keeps<'_> {
    fn lend(self, data: LentData<ModelLent, 1>) {
        self.units.borrow_mut().push(data);
    }
}

impl Sends<ModelRoom, 1, MSDU> for Keeps<'_> {
    /// It raises nothing, so it is granted none.
    const BUFFERS: usize = usize::MAX;
    type Stands = OnItsOwnHart;

    fn linked(&mut self, _: Peer<1>, _: Eui48, _: Duration) {}
    fn left(&mut self, _: Peer<1>) {}
    fn raised(&mut self) -> QueueSet<1> {
        QueueSet::EMPTY
    }
    type Way<'n>
        = NoWay
    where
        Self: 'n;

    /// Nothing was raised.
    fn way(&mut self, _: Peer<1>) -> GrantWay<NoWay> {
        GrantWay::Taken
    }
    fn answer(&mut self) -> Option<network::Answer<ModelRoom, 1, MSDU>> {
        None
    }
}

impl NetworkWake for Keeps<'_> {
    fn poll_ready(&mut self, _: &mut Context<'_>) -> NetworkReady {
        NetworkReady {
            receives: self.room.get(),
            ..NetworkReady::default()
        }
    }
}

/// What the test has beside the data's level: the air with the network on it, whether that sends the station
/// data, and the units that the network behind the station keeps.
struct World {
    air: RefCell<Air>,
    says: Cell<bool>,
    kept: RefCell<Vec<LentData<ModelLent, 1>>>,
    /// What that network raised of its room.
    room: Cell<Signal>,
    /// Whether its room grows as the next pass begins.
    grows: Cell<bool>,
    gate: Gate,
    asked: Asked,
    /// When the first octet of each frame went.
    went: RefCell<Vec<(u8, Instant)>>,
}

/// A question to the level of its engine.
#[derive(Default)]
struct Asked {
    lies: Cell<bool>,
    waits: RefCell<Option<Waker>>,
    answered: Cell<u32>,
}

impl<P, E, V> level::Reads<P, E, V> for &Asked {
    fn read(&mut self, _: &P, _: &mut E, _: &mut V, cx: &mut Context<'_>) {
        if self.lies.take() {
            self.answered.set(self.answered.get() + 1);
        }
        *self.waits.borrow_mut() = Some(cx.waker().clone());
    }
}

/// Whether the data's level begins an installation, and what is under the port goes down.
struct Gate {
    open: Cell<bool>,
    /// Those that wait at it.
    waits: [AtomicWaker; 2],
}

impl Gate {
    fn set(&self, open: bool) {
        self.open.set(open);
        self.waits.iter().for_each(AtomicWaker::wake);
    }

    async fn passes(&self, who: usize) {
        poll_fn(|cx| {
            self.waits[who].register(cx.waker());
            match self.open.get() {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        })
        .await;
    }
}

/// A data frame of the network's to the station, of LLC and SNAP and a few octets.
fn data() -> Vec<u8> {
    let mut frame = vec![0x08, 0x02, 0, 0];
    for address in [OWN, BSSID, BSSID] {
        frame.extend(address);
    }
    frame.extend([0, 0, 0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0, 1, 2, 3, 4]);
    frame
}

/// What wakes the data's level. A pass registers with it first of all, behind the end of the wait: there the network's
/// room may grow, and wakes nobody.
struct Told<'a> {
    told: &'a AtomicWaker,
    world: &'a World,
}

impl QueueNotify for Told<'_> {
    fn register(&self, cx: &mut Context<'_>) {
        QueueNotify::register(self.told, cx);
        if self.world.grows.take() {
            self.world.room.set(Signal::Raised);
        }
    }
    fn notify(&self) {
        QueueNotify::notify(self.told);
    }
}

/// The data's level: one installation behind the other over `air`, what each showed in `shown`.
struct Radio<'p, T> {
    lane: radio::RadioEnd<'p, OfRadio<T>, PortOn>,
    station: station::RadioEnd<'p, OfStation<T>, ModelBlock, ModelCaps>,
    up: Up<'p, OfUnits<T>, ModelLent, ModelMeta, 1, UNITS>,
}

async fn data_level<T: Once>(
    level: Radio<'_, T>,
    world: &World,
    shown: &RefCell<Vec<Shown>>,
    (told, controller): (&AtomicWaker, &AtomicWaker),
    clock: &VirtualClock,
    by: By,
) {
    let Radio {
        mut lane,
        mut station,
        mut up,
    } = level;
    for installation in 0.. {
        up.take_read();
        assert!(
            up.desk().is_whole(),
            "an installation begins with every ticket"
        );
        let (lane, station, up) = (&mut lane, &mut station, &mut up);
        let installed = pin!(branded::<PortPools<StationModel>, _>(
            async move |mint, _grant| {
                let install: Install<'_, _> = mint.into_pools();
                // The station has its block for the program's life, one of this port's too.
                let mut port = Port::new(install.key, port_on(1)).behind(installation, 1);
                world.gate.passes(0).await;
                let mut behind = Keeps {
                    units: &world.kept,
                    room: &world.room,
                };
                let mut fragments = [const { FragmentContext::new() }; 3];
                let mut place = MaybeUninit::uninit();
                let mut engine = DataEngine::<'_, '_, T>::place(
                    &mut place,
                    (
                        oer_protocols_ieee80211_core_datapath::engine::OneShare,
                        oer_protocols_ieee80211_core_datapath::engine::Lending {
                            section: 8,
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
                        IndividualAddress::new(Eui48::new(OWN)).unwrap(),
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
                        station,
                        &mut engine,
                        Around {
                            port: &mut port,
                            network: &mut behind,
                            events: &mut (),
                            draws: &mut Nobody,
                            reads: &mut &world.asked,
                        },
                        up,
                        (&Told { told, world }, controller),
                        &clock,
                    )
                    .await;
                    shown.borrow_mut().push(Shown::default());
                    return (released, ());
                }
                let mut has = Shown::default();
                let mut between = Between::FIRST;
                loop {
                    let passed = poll_fn(|cx| {
                        told.register(cx.waker());
                        up.take_read();
                        let now = clock.now();
                        port.set_clock(now);
                        let came = Came::poll(&mut port, &mut behind, cx, now);
                        let mut turn = Turn::<
                            Port<'_>,
                            (Keeps<'_>, (), Up<'_, OfUnits<T>, _, _, 1, UNITS>, Nobody),
                        > {
                            port: &mut port,
                            network: &mut behind,
                            events: &mut (),
                            told: up,
                            draws: &mut Nobody,
                            now,
                        };
                        Poll::Ready(level::pass(
                            &mut level,
                            station,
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
                        shown.borrow_mut().push(has);
                        return (released, ());
                    }
                    between = passed.between;
                    has.tuned = tuned(&port);
                    let on = has.tuned.last().copied().map(channel);
                    let went = core::mem::take(port.published_mut());
                    for frame in went.iter().flat_map(|publication| &publication.frames) {
                        has.went.push(frame[0]);
                        world.went.borrow_mut().push((frame[0], clock.now()));
                        let on = on.expect("a frame goes on a channel");
                        if let Some(answer) = world.air.borrow_mut().hears(clock.now(), on, frame) {
                            port.land(&answer, RxMeta::unavailable(on));
                        }
                    }
                    if world.says.take() {
                        port.land(&data(), RxMeta::unavailable(on.expect("it runs")));
                        continue;
                    }
                    if passed.acted.is_raised() {
                        continue;
                    }
                    let network = &mut behind;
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
                    poll_fn(|cx| {
                        if came.as_mut().poll(cx).is_ready() {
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

/// The channels that `port` was tuned to, one behind the other.
fn tuned(port: &Port<'_>) -> Vec<u8> {
    let programmed = port.record().iter();
    programmed
        .filter_map(|programmed| match programmed {
            Programmed::Channel(channel) => Some(channel.number()),
            _ => None,
        })
        .collect()
}

/// Whose loop the level's task is.
#[derive(Clone, Copy, Eq, PartialEq)]
enum By {
    /// The product's, on an air that nobody answers on.
    Product,
    /// The test's, around the product's pass, with the test's network on the air.
    Test,
}

type MachineIn = application::MachineOf<'static, 'static, 'static, Model<Linked>>;
type ControllerIn = ControllerOf<'static, 'static, 'static, 'static, Model<Linked>>;

/// What a script has happen beside the application.
#[derive(Clone, Copy)]
enum Does {
    /// The network on the air sends the station a frame.
    SaysData,
    /// The network behind the station lets go of what it keeps.
    LetsGo,
    /// The data's level and what is under the port rest where they are, or go on.
    Holds,
    /// The network on the air is one of WPA3.
    SpeaksWpa3,
    /// These went, by their first octets, so long behind the first.
    HasSent(&'static [(u8, Duration)]),
    GoesOn,
    /// The level is asked of its engine, and has answered this often.
    Asks,
    HasAnswered(u32),
    /// The level is woken for nothing, and the network's room grows between the end of its wait and its pass.
    Grows,
    /// A receive round has begun since.
    HasTakenIt,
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

/// Answer each question for what is under the port, and count them.
async fn under_the_port(mut asked: Answering<'_, Down, ()>, downs: &Cell<u32>, gate: &Gate) {
    loop {
        asked.arrived().await;
        gate.passes(1).await;
        asked.next().await.give(());
        downs.set(downs.get() + 1);
    }
}

/// The application's ends: the station's, and the radio's.
struct Asks<'d, K> {
    network: exchange::Asking<
        'd,
        oer_protocols_ieee80211_core_roles_sta::machine::StaProfile<K>,
        application::Named<K>,
    >,
    connect: exchange::Asking<'d, (), application::ConnectEnd>,
    disconnect: exchange::Asking<'d, (), ()>,
    stop: RadioStop<'d>,
    standing: exchange::Asking<'d, (), application::Standing>,
}

/// Run `script` as the application of a radio whose level is `by`: what each installation showed, but for
/// the last one, and how often all under the port went down.
fn station_of<T: Once>(
    by: By,
    script: impl AsyncFnOnce(Asks<'_, ModelCaps>, &VirtualClock, &dyn Fn(Does)),
) -> (Vec<Shown>, u32) {
    with_secrets::<T>(by, async |asks, _, clock, does| {
        script(asks, clock, does).await;
    })
}

/// The same with the end that asks for secrets.
fn with_secrets<T: Once>(
    by: By,
    script: impl AsyncFnOnce(Asks<'_, ModelCaps>, Asker<'_>, &VirtualClock, &dyn Fn(Does)),
) -> (Vec<Shown>, u32) {
    let (radio_lane, station_lane) = (&mut RadioLane::<T>::new(), &mut StationLane::new());
    let unit_lane = &mut UnitLane::<ModelLent, ModelMeta, 1, UNITS>::new();
    let (desk, stop) = (&mut Desk::new(), &mut RadioStopDesk::new());
    let (curve, down) = (&mut Exchange::new(), &mut Exchange::new());
    let (of_radio, rights) = Rights::<Own<T>>::of_one_test().next();
    let (of_station, rights) = rights.next();
    let (of_units, _) = rights.next();
    let Circulating {
        send,
        receive,
        raise,
        take,
        tickets,
    } = radio_lane.split(Grant::of(of_radio));
    let radio_end = radio::RadioEnd {
        commands: receive,
        ends: raise,
    };
    let radio_up = radio::ControllerEnd {
        commands: send,
        ends: take,
    };
    let radio_tickets = RadioTickets::of(tickets);
    let Circulating {
        send,
        receive,
        raise,
        take,
        tickets,
    } = station_lane.split(Grant::of(of_station));
    let station_end = station::RadioEnd {
        commands: receive,
        ends: raise,
    };
    let station_up = station::ControllerEnd {
        commands: send,
        ends: take,
    };
    let station_tickets = StationTickets::of(tickets);
    let Circulating {
        send,
        receive,
        raise,
        take,
        tickets,
    } = unit_lane.split(Grant::of(of_units));
    let up = Up::new(RadioUnits {
        desk: UnitDesk::new::<WINDOW, MODEL_PLACES>(tickets, Shares::constant::<2, 3, 4>()),
        units: send,
        read: take,
    });
    let units_up = ControllerUnits {
        units: receive,
        read: raise,
    };
    let (mut secrets, mut token) = (secret::Desk::new(), Exchange::new());
    let (secrets, token) = (&mut secrets, &mut token);
    let (asks, mut answers) = desk.split();
    let (stop, mut stops) = stop.split();
    let asks = Asks {
        network: asks.network,
        connect: asks.connect,
        disconnect: asks.disconnect,
        stop,
        standing: asks.standing,
    };
    let (ask_curve, asked_curve) = curve.split();
    let (ask_down, asked_down) = down.split();
    let (asker, secret_answers) = secrets.split();
    let (ask_token, token) = token.split();

    let clock = VirtualClock::new();
    let (level_told, controller_told) = (AtomicWaker::new(), AtomicWaker::new());
    let world = World {
        air: RefCell::new(Air::new(Network::Open, Duration::ZERO)),
        says: Cell::new(false),
        kept: RefCell::default(),
        room: Cell::new(Signal::Quiet),
        grows: Cell::new(false),
        gate: Gate {
            open: Cell::new(true),
            waits: [const { AtomicWaker::new() }; 2],
        },
        asked: Asked::default(),
        went: RefCell::default(),
    };
    let (shown, downs) = (RefCell::default(), Cell::new(0));
    {
        let level = pin!(data_level(
            Radio {
                lane: radio_end,
                station: station_end,
                up,
            },
            &world,
            &shown,
            (&level_told, &controller_told),
            &clock,
            by,
        ));
        let policy = retry(Attempts::AtMost(core::num::NonZeroU16::MIN));
        let policy: &'static _ = Box::leak(Box::new(policy));
        let policies = Policies {
            arbiter: ArbiterPolicy {
                absence: ms(20),
                quiet: Duration::ZERO,
                lead: Duration::ZERO,
                ..ArbiterPolicy::DEFAULT
            }
            .alone()
            .unwrap(),
            station: StationPolicy {
                retry: policy,
                behind_a_link: BEHIND_A_LINK,
            },
            radio: &STEADY,
        };
        // No size of them hangs on the test's name.
        let grounds = (
            &mut Ground::<{ size_of::<ArbiterOf<'static, Model<Linked>>>() }>::new(),
            &mut Ground::<{ size_of::<MachineIn>() }>::new(),
            &mut Ground::<{ size_of::<ControllerIn>() }>::new(),
        );
        let controller = pin!(async {
            match application::serve::<Model<T>, _, _, _, _, UNITS, 2, _, _, _>(
                Program {
                    ends: &mut Ends {
                        radio: radio_up,
                        station: station_up,
                        units: units_up,
                    },
                    rest: AtRest {
                        radio: radio_tickets,
                        station: station_tickets,
                        block: ModelBlock::of_nobody(),
                        link: leaked(),
                        pairwise: leaked(),
                        group: leaked(),
                        curve: ask_curve,
                        under_the_port: ask_down,
                    },
                    answers: &mut answers,
                    stop: &mut stops,
                    secrets: (secret_answers, ask_token),
                    making: Box::leak(Box::new(MaybeUninit::uninit())),
                    rounds: RoundsATurn::new(core::num::NonZeroU16::new(16).unwrap()),
                    down: Down,
                },
                Grounds {
                    arbiter: grounds.0,
                    machine: grounds.1,
                    controller: grounds.2,
                },
                (
                    || {
                        let channels = StationChannel::all(
                            &oer_protocols_radio_regulatory::TEST_DOMAIN,
                            [1, NETWORK_ON].map(channel),
                        );
                        configuration(channels.unwrap(), FOREVER, 0)
                    },
                    &policies,
                ),
                Lent {
                    engines: &mut software(),
                    random: &mut Draws::Same,
                    events: &mut (),
                    drops: &mut (),
                },
                (&controller_told, &level_told),
                &&clock,
                GroupCapacity::<2>::new(),
            )
            .await {}
        });
        let under = pin!(under_the_port(asked_down, &downs, &world.gate));
        let does = |does| match does {
            Does::SaysData => {
                world.says.set(true);
                level_told.wake();
            }
            Does::LetsGo => {
                let kept = world.kept.take();
                assert!(!kept.is_empty(), "it keeps a unit");
            }
            Does::Holds => world.gate.set(false),
            Does::SpeaksWpa3 => world.air.borrow_mut().is = Network::Wpa3,
            Does::HasSent(expected) => {
                let went = world.went.borrow();
                let first = went.first().expect("something went").1;
                let went = went
                    .iter()
                    .map(|(what, at)| (*what, at.saturating_duration_since(first)));
                assert_eq!(went.collect::<Vec<_>>(), expected);
            }
            Does::GoesOn => world.gate.set(true),
            Does::Asks => {
                world.asked.lies.set(true);
                let waits = world.asked.waits.take();
                waits.expect("a level that sleeps waits for it").wake();
            }
            Does::HasAnswered(often) => assert_eq!(world.asked.answered.get(), often),
            Does::Grows => {
                world.grows.set(true);
                level_told.wake();
            }
            Does::HasTakenIt => {
                assert!(!world.grows.get(), "a pass began");
                assert_eq!(world.room.get(), Signal::Quiet, "a round took the word");
            }
        };
        let owner = pin!(async {
            curve::serve(&mut Software, &mut (asked_curve, (token, ()))).await;
        });
        let script = pin!(script(asks, asker, &clock, &does));
        runs(&clock, &mut [script, level, controller, under, owner]);
    }
    (shown.into_inner(), downs.get())
}

/// Name the network, or one that is nowhere, and connect: what it came to.
async fn connects<'d>(
    asks: Asks<'d, ModelCaps>,
    ours: bool,
) -> (Result<Connected, StationRefusal>, Asks<'d, ModelCaps>) {
    let Asks {
        network,
        connect,
        disconnect,
        stop,
        standing,
    } = asks;
    let (named, network) = network
        .ask(profile(ours, Network::Open, 0))
        .answered()
        .await;
    assert!(matches!(named, Ok(Ok(()))), "it rests, and takes a network");
    let (came, connect) = connect.ask(()).answered().await;
    let asks = Asks {
        network,
        connect,
        disconnect,
        stop,
        standing,
    };
    (came.expect("the task lives"), asks)
}

/// Stop the installation.
async fn stops(asks: Asks<'_, ModelCaps>) -> Asks<'_, ModelCaps> {
    let (ended, stop) = asks.stop.ask(()).answered().await;
    assert_eq!(ended, Ok(()));
    Asks { stop, ..asks }
}

#[test]
fn a_second_start_behind_a_stop_is_as_the_first() {
    let (shown, downs) = station_of::<Linked>(By::Test, async |mut asks, _, _| {
        for _ in 0..2 {
            // An installation knows no network of the last one's.
            let (came, connect) = asks.connect.ask(()).answered().await;
            assert!(matches!(came, Ok(Err(StationRefusal::NoNetwork))));
            asks.connect = connect;
            let (came, left) = connects(asks, true).await;
            let Ok(Connected::Linked(link)) = came else {
                panic!("{came:?}");
            };
            assert_eq!(link.channel.number(), NETWORK_ON);
            let (stands, standing) = left.standing.ask(()).answered().await;
            assert_eq!(stands.unwrap().link, LinkStands::Linked(link));
            let (_, disconnect) = left.disconnect.ask(()).answered().await;
            let (stands, standing) = standing.ask(()).answered().await;
            assert_eq!(stands.unwrap().link, LinkStands::None);
            // The network is the station's until a stop.
            let (came, connect) = left.connect.ask(()).answered().await;
            assert!(matches!(came, Ok(Ok(Connected::Linked(_)))));
            asks = stops(Asks {
                disconnect,
                standing,
                connect,
                ..left
            })
            .await;
            let (stands, standing) = asks.standing.ask(()).answered().await;
            assert_eq!(stands.unwrap().link, LinkStands::None);
            asks.standing = standing;
        }
    });
    let [first, second] = &shown[..] else {
        panic!("{} installations ended", shown.len());
    };
    assert!(!first.went.is_empty());
    assert_eq!(first, second);
    assert_eq!(downs, 2, "all under the port goes down with each stop");
}

#[test]
fn a_radio_that_finds_no_network_stops_and_starts_again() {
    let (shown, downs) = station_of::<Alone>(By::Product, async |mut asks, _, _| {
        for _ in 0..3 {
            let (came, left) = connects(asks, true).await;
            assert!(matches!(came, Ok(Connected::GivenUp(_))), "{came:?}");
            let (stands, standing) = left.standing.ask(()).answered().await;
            assert!(matches!(stands.unwrap().link, LinkStands::GivenUp(_)));
            asks = stops(Asks { standing, ..left }).await;
        }
    });
    assert_eq!((shown.len(), downs), (3, 3));
}

/// A level that has nothing to do is woken by a question of its engine and answers it, each time once.
#[test]
fn a_question_of_the_engine_is_answered_by_a_level_that_rests() {
    station_of::<Asking>(By::Product, async |asks, clock, does| {
        let (_, asks) = connects(asks, true).await;
        for often in 1..3 {
            clock.wait_until(clock.now().saturating_add(ms(5))).await;
            does(Does::Asks);
            clock.wait_until(clock.now().saturating_add(ms(1))).await;
            does(Does::HasAnswered(often));
        }
        stops(asks).await;
    });
}

/// What comes between the end of a wait and the pass behind it is not in what that pass is over, and wakes nobody: the
/// level sees it before it waits again.
#[test]
fn what_comes_between_a_wait_and_its_pass_is_not_lost() {
    station_of::<Grown>(By::Product, async |asks, clock, does| {
        let (_, asks) = connects(asks, true).await;
        clock.wait_until(clock.now().saturating_add(ms(5))).await;
        does(Does::Grows);
        // The time goes on only where every task rests.
        clock
            .wait_until(clock.now().saturating_add(Duration::from_micros(1)))
            .await;
        does(Does::HasTakenIt);
        stops(asks).await;
    });
}

#[test]
fn a_stop_ends_a_connect_that_is_out_and_the_next_start_links() {
    let (shown, _) = station_of::<Stopped>(By::Test, async |asks, clock, _| {
        let Asks {
            network,
            connect,
            disconnect,
            stop,
            standing,
        } = asks;
        let (_, network) = network
            .ask(profile(false, Network::Open, 0))
            .answered()
            .await;
        let out = connect.ask(());
        // It is at its scan.
        clock.wait_until(clock.now().saturating_add(ms(5))).await;
        let (ended, stop) = stop.ask(()).answered().await;
        assert_eq!(ended, Ok(()));
        let (came, connect) = out.answered().await;
        assert!(matches!(came, Ok(Ok(Connected::Replaced))), "{came:?}");
        let asks = Asks {
            network,
            connect,
            disconnect,
            stop,
            standing,
        };
        let (came, asks) = connects(asks, true).await;
        assert!(matches!(came, Ok(Connected::Linked(_))), "{came:?}");
        stops(asks).await;
    });
    assert_eq!(shown.len(), 2);
}

/// A Stop that lies there with a Connect goes first: the Connect is of the next installation, for which no network is
/// named yet.
#[test]
fn a_stop_goes_before_a_connect_that_came_with_it() {
    station_of::<Idle>(By::Test, async |asks, _, _| {
        let Asks {
            network,
            connect,
            disconnect,
            stop,
            standing,
        } = asks;
        let (_, network) = network
            .ask(profile(false, Network::Open, 0))
            .answered()
            .await;
        let (out, ends) = (connect.ask(()), stop.ask(()));
        let (ended, stop) = ends.answered().await;
        assert_eq!(ended, Ok(()));
        let (came, connect) = out.answered().await;
        assert!(
            matches!(came, Ok(Err(StationRefusal::NoNetwork))),
            "{came:?}"
        );
        stops(Asks {
            network,
            connect,
            disconnect,
            stop,
            standing,
        })
        .await;
    });
}

/// The network behind the station may keep a unit after the link is gone, and lets go of it without a word. That wakes
/// the release, so the stop ends at once behind that, and no sooner.
#[test]
fn a_stop_waits_for_a_unit_that_is_let_go_without_a_word() {
    let (shown, _) = station_of::<Keeping>(By::Test, async |asks, clock, does| {
        let (came, asks) = connects(asks, true).await;
        assert!(matches!(came, Ok(Connected::Linked(_))), "{came:?}");
        does(Does::SaysData);
        clock.wait_until(clock.now().saturating_add(ms(5))).await;
        let mut stop = asks.stop.ask(());
        let lets_go = clock.now().saturating_add(ms(100));
        clock.wait_until(lets_go).await;
        stop = stop.try_answered().err().expect("the unit is out");
        does(Does::LetsGo);
        let (ended, _) = stop.answered().await;
        assert_eq!(ended, Ok(()));
        assert_eq!(clock.now(), lets_go, "no clock moved it");
    });
    assert_eq!(shown.len(), 1);
}

/// Ask for a network's secret for both WPA2 and WPA3.
async fn secret_of(asker: &mut Asker<'_>) {
    let secret = asker.secret(secret::Network {
        name: NetworkName::new(b"open-net").unwrap(),
        password: Password::Wpa2AndWpa3(Passphrase::new(b"a long password").unwrap(), None),
    });
    assert!(matches!(secret.await, Ok(Secret::Wpa2AndWpa3 { .. })));
}

/// A secret needs no radio: it is made before the first installation, beside a link, which stands, and while a
/// stop is out.
#[test]
fn a_secret_is_made_whatever_the_radio_does() {
    let (shown, downs) = with_secrets::<Secrets>(By::Test, async |asks, mut asker, _, does| {
        does(Does::Holds);
        secret_of(&mut asker).await;
        does(Does::GoesOn);
        let (came, asks) = connects(asks, true).await;
        let Ok(Connected::Linked(link)) = came else {
            panic!("{came:?}");
        };
        secret_of(&mut asker).await;
        let (stands, standing) = asks.standing.ask(()).answered().await;
        assert_eq!(stands.unwrap().link, LinkStands::Linked(link));
        does(Does::Holds);
        let stop = asks.stop.ask(());
        secret_of(&mut asker).await;
        let stop = stop.try_answered().err().expect("the port is not down yet");
        does(Does::GoesOn);
        let (ended, stop) = stop.answered().await;
        assert_eq!(ended, Ok(()));
        let asks = Asks {
            stop,
            standing,
            ..asks
        };
        let (came, asks) = connects(asks, true).await;
        assert!(matches!(came, Ok(Connected::Linked(_))), "{came:?}");
        stops(asks).await;
    });
    assert_eq!((shown.len(), downs), (2, 2));
}

/// The first Commit of the program's life goes as soon as it is computed: nothing else wakes the controller, for the
/// network says nothing more.
#[test]
fn the_first_commit_goes_as_the_scan_ends() {
    station_of::<Secured>(By::Test, async |asks, clock, does| {
        does(Does::SpeaksWpa3);
        let network = profile(true, Network::Wpa3, 0);
        let (named, _network) = asks.network.ask(network).answered().await;
        assert!(matches!(named, Ok(Ok(()))));
        let _connect = asks.connect.ask(());
        clock.wait_until(clock.now().saturating_add(ms(900))).await;
        // A Probe Request on each of the two channels, 10 ms apart.
        const SENT: [(u8, Duration); 3] = [(0x40, ms(0)), (0x40, ms(10)), (0xb0, ms(20))];
        does(Does::HasSent(&SENT));
    });
}

/// What is under the port goes down in the moment in which the stop is asked.
#[test]
fn a_stop_ends_with_no_time_between() {
    station_of::<Felled>(By::Test, async |asks, clock, _| {
        let (came, asks) = connects(asks, true).await;
        assert!(matches!(came, Ok(Connected::Linked(_))), "{came:?}");
        let then = clock.now();
        stops(asks).await;
        assert_eq!(clock.now(), then);
    });
}
