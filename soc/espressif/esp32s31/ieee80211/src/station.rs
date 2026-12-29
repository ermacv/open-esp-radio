//! The application's level: what is made of the radio's places as the program starts, and the tasks of the
//! session and of the controller.

use core::mem::MaybeUninit;
use core::num::NonZeroU16;

use oer_ip_espressif_tsens_driver::TemperatureSensor;
use oer_ip_espressif_wifi_mac_block::receive::RxRingParts;
use oer_ip_espressif_wifi_mac_block::transmit::TxRoom;
use oer_portable_crypto_contracts_engine::curve::{Completion, Engine as CurveEngine, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::exchange::{Answering, Exchange};
use oer_portable_memory_hand_over::{AtomicWaker, Grant};
use oer_portable_memory_placement::{Ground, Occupied, Rights, Uncached as Lies, pinned};
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Duration;
use oer_portable_values_bounded::{Index, Set};
use oer_protocols_bridges_ieee80211_ethernet::{Interface, Lanes as BridgeLanes};
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel as _;
use oer_protocols_ieee80211_core_arbiter::CheckedArbiterPolicy;
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_controller::station::StationPolicy;
use oer_protocols_ieee80211_core_datapath::engine::StationTickets;
use oer_protocols_ieee80211_core_datapath::heard::{Shares, UnitDesk};
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_sta::machine::{
    GroupCapacity, ScanChannels, ScanEnds, StaConfig,
};
use oer_protocols_ieee80211_core_roles_sta::policy::StaPolicy;
use oer_protocols_ieee80211_core_roles_sta::request::StationListenInterval;
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_ieee80211_core_security_rsn::sae::token::TokenAsker;
use oer_protocols_ieee80211_core_upper_mac::block_ack::TxBlockAckPolicy;
use oer_protocols_ieee80211_runtime::heard::{ControllerUnits, RadioUnits};
use oer_protocols_ieee80211_runtime::secret::Asker;
use oer_protocols_ieee80211_runtime::station_alone::application::{
    self, AtRest, Ends, Grounds, Lent as Lending, Policies, Program,
};
use oer_protocols_ieee80211_runtime::station_alone::level::Up;
use oer_protocols_ieee80211_runtime::{curve, radio, station};
use oer_protocols_ieee80211_wire::address::OwnAddress;
use oer_protocols_ieee80211_wire::power::Decibels;
use oer_protocols_ieee80211_wire::rates::SupportedRate;
use oer_protocols_ieee80211_wire::station::AssociationCapabilities;
use oer_protocols_radio_regulatory::Mbm;
use oer_soc_espressif_esp32s31_composition::start::SystemClock;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::link::{Link, SessionLink};
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::server::TaskServer;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::transmit::CONTENDER_QUEUES;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::wifi::RxSide;
use oer_soc_espressif_esp32s31_drivers_radio_ieee80211::{
    MacSeen, Receive, ReceiveQueues, RingRest,
};
pub use oer_soc_espressif_esp32s31_drivers_radio_phy::tracking::Busy;
use oer_soc_espressif_esp32s31_drivers_radio_phy::wait::PhyTimer;
use oer_soc_espressif_esp32s31_drivers_radio_phy::{NoopPhyObserver, PhyPlace};
use oer_soc_espressif_esp32s31_drivers_radio_session::{self as session, Release};
use oer_soc_espressif_esp32s31_hal::radio::domain::Reference;
use oer_soc_espressif_esp32s31_hal::system::cycles::CycleCounter;
use oer_soc_espressif_esp32s31_hal::system::root::RadioHardware;
use oer_soc_espressif_family_radio_ieee80211_policy::station::association;
use oer_soc_espressif_family_radio_ieee80211_transmit_book::Book;

use crate::level::{Counts, Lanes, Start};
use crate::memory::{
    ARBITER, BUFFERS, Between, Bridge, CONTROLLER, Caps, CountedAsks, Dma, GROUPS,
    LONGEST_RECEIVED, MACHINE, NetPort, OfImage, OfPlaces, OfRadio, OfStation, OfUnits, On, Places,
    RECEIVE_BUFFERS, RING, Ring, STAGING, Stages, Station, Table, UNITS, WINDOW,
};
use crate::network::Net;
use crate::parts::{self, Identity, SessionParts};

/// What the station says of itself as it associates, of the image's set and of its receive side.
pub const ASSOCIATION: AssociationCapabilities =
    association::<Caps, RECEIVE_BUFFERS, LONGEST_RECEIVED>();

/// The application's numbers of the radio and of the station.
pub struct Settings {
    /// The channels that the scan visits, of the network's domain, and the 40 MHz channels that a join of
    /// that width may tune.
    pub channels: ScanChannels<On>,
    pub wide_channels: &'static [On],
    /// What the port is made for before its first run is asked: any channel of the domain.
    pub first: On,
    /// The most that is sent at, beside what the domain, the board and the PHY allow.
    pub power_cap: Option<Mbm>,
    /// How long RF stays open for nobody. The PHY is tracked at the vendor's period and thresholds.
    pub rf_idle: Duration,
    /// What a tracking pass does about a channel that is busy where the receiver's gain is calibrated.
    pub busy: Busy,
    pub failing: &'static RadioPolicy,
    pub station: StationPolicy,
    /// How visits of other channels lie beside the link.
    pub arbiter: CheckedArbiterPolicy<On>,
    /// How long the scan listens on a channel, and where it ends.
    pub dwell: Duration,
    pub scan_ends: ScanEnds,
    pub skipped_absences: u8,
    pub access_point_margin: Decibels,
    pub listen_interval: StationListenInterval,
    pub block_ack: &'static TxBlockAckPolicy,
    pub joins: StaPolicy,
}

impl Settings {
    /// What each station is built of.
    fn config(&self, identity: &Identity) -> StaConfig<On> {
        StaConfig {
            address: OwnAddress::new(identity.addresses.station),
            channels: self.channels,
            wide_channels: self.wide_channels,
            dwell: self.dwell,
            scan_ends: self.scan_ends,
            skipped_absences: self.skipped_absences,
            access_point_margin: self.access_point_margin,
            supported_rates: RATES,
            basic_rates: BASIC,
            association: &ASSOCIATION,
            listen_interval: self.listen_interval,
            tx_block_ack: Some(self.block_ack),
            policy: self.joins,
        }
    }
}

/// How much of a pre-shared key a turn of the controller's task takes: 82 us of the hash engine from its
/// 240 MHz reference, and the whole key 45 ms of turns (`HW726_S31_PASSWORD_KEY_20261228`).
const ROUNDS_A_TURN: RoundsATurn = RoundsATurn::new(const { NonZeroU16::new(16).unwrap() });

/// The rates of 802.11b and 802.11g, which the port sends and receives.
const RATES: Set<SupportedRate> = Set::all();
/// Those that a station of 2.4 GHz marks as basic.
///
/// SOURCE: IEEE Std 802.11-2024, 16.2.3.4: a station of the HR PHY has 1, 2, 5.5 and 11 Mb/s.
const BASIC: Set<SupportedRate> = SupportedRate::Dsss1M
    .set()
    .union(SupportedRate::Dsss2M.set())
    .union(SupportedRate::Cck5M5.set())
    .union(SupportedRate::Cck11M.set());

/// The state that the receive path and the bridge to the network read and write without the cache, each in a static of the image's.
pub struct Uncached<T: Table, const PORT: usize> {
    pub ring: Lies<'static, MaybeUninit<Ring>>,
    pub stages: Lies<'static, Stages>,
    pub between: Lies<'static, Between>,
    pub port: Lies<'static, Ground<PORT>>,
    pub bridge: Lies<'static, Bridge<T>>,
}

/// The rights of the controller's lanes.
pub struct LaneRights {
    radio: OfRadio,
    station: OfStation,
    units: OfUnits,
}

/// They, and the rights behind them.
pub fn lanes(rights: Rights<OfImage>) -> (Rights<OfPlaces>, LaneRights) {
    let (radio, rights) = rights.next();
    let (station, rights) = rights.next();
    let (units, rights) = rights.next();
    let lanes = LaneRights {
        radio,
        station,
        units,
    };
    (rights, lanes)
}

/// What the start has of the chip for the radio.
pub struct Found {
    pub radio: RadioHardware,
    /// The radio's share of the clock tree.
    pub reference: Reference,
    /// What the MAC's handler latches.
    pub seen: MacSeen,
    pub identity: Identity,
    pub cycles: CycleCounter,
    pub clock: SystemClock,
}

/// The application's ends.
pub type Asks = application::Asks<'static, Caps>;
/// The ends of the curve engine's owner: a handshake, for which an access point waits, before a token.
pub type CurveAnswers = (CurveAnswer<StationAsker>, (CurveAnswer<TokenAsker>, ()));
type CurveAnswer<A> = Answering<'static, Question<A>, Completion<A>>;

/// The radio, put together: each part for its task.
pub struct Made<T: Table, const ENGINE: usize, const PORT: usize> {
    /// For [`radio_level`](crate::radio_level).
    pub level: Start<T, ENGINE, PORT>,
    pub session: Session<T>,
    pub controller: Controller<T>,
    /// The questions for the curve's engine, for [`curve`](oer_protocols_ieee80211_runtime::curve::serve).
    pub curve: CurveAnswers,
    /// The application's ends.
    pub asks: Asks,
    /// The application's end for the secret of a network.
    pub secrets: Asker<'static>,
    /// The application's end for what the radio's level counted.
    pub counted: CountedAsks<T>,
    /// The port of the network behind the station.
    pub net: &'static mut NetPort<T>,
}

/// The session's side, everything off.
pub struct Session<T: Table> {
    parts: SessionParts,
    link: SessionLink<T::Notify>,
    release: Answering<'static, Release, ()>,
    policy: session::Policy,
    cycles: CycleCounter,
}

/// The controller's side.
pub struct Controller<T: Table> {
    program: Program<'static, Station, UNITS>,
    grounds: Grounds<'static, ARBITER, MACHINE, CONTROLLER>,
    told: &'static AtomicWaker,
    level: T::Notify,
    settings: &'static Settings,
    identity: Identity,
}

/// Put the radio together in `places` and `uncached`, over `dma`: nothing of it runs. `notify` pends the
/// radio's level.
pub fn place<T: Table, const ENGINE: usize, const PORT: usize>(
    LaneRights {
        radio: of_radio,
        station: of_station,
        units: of_units,
    }: LaneRights,
    places: &'static mut Places<T, ENGINE>,
    uncached: Uncached<T, PORT>,
    dma: Dma,
    found: Found,
    settings: &'static Settings,
    notify: impl Fn() -> T::Notify,
) -> Made<T, ENGINE, PORT> {
    let Found {
        radio,
        reference,
        seen,
        identity,
        cycles,
        clock,
    } = found;
    let (parts, walker) = parts::split(&mut places.domain, radio, reference);
    let (link, session_link) = places.link.write(Link::new(&notify)).split();

    // The receive side: the ring's buffers first, then the station's own block, then the transmit side's, and the
    // rest are spares.
    let Dma {
        arena,
        fresh,
        rx,
        tx,
    } = dma;
    let ([handles @ .., own], mut fresh) = fresh.first::<{ RING + 1 }>();
    let book = Book::place(&mut places.book, CONTENDER_QUEUES);
    // The first is the station's own for good, and the others are the port's to lend.
    let block = book.block(Index::constant::<0>(), TxRoom::of(arena.whole(own)));
    for (at, room) in Index::<BUFFERS>::every().skip(1).zip(fresh.by_ref()) {
        book.give(at, TxRoom::of(arena.whole(room)));
    }
    let (at, down) = ReceiveQueues::open(uncached.between, places.long.each_mut(), fresh);
    let ring = RingRest::new(
        Occupied::fill(
            &mut places.ring,
            RxRingParts {
                table: rx,
                walker,
                arena,
                ring: handles,
            },
        ),
        uncached.ring,
        cycles,
    );
    let rx = RxSide::new::<BUFFERS>(
        arena,
        uncached.stages,
        Receive::new(TaskServer::new(), down),
    );

    // The bridge to the network.
    let bridge = uncached.bridge.into_mut();
    let lanes = bridge.lanes.write(BridgeLanes::new(
        AtomicWaker::new(),
        AtomicWaker::new(),
        notify(),
        notify(),
        notify(),
        notify(),
    ));
    let (net_radio, net) = lanes.split(
        &mut bridge.marks,
        (&mut places.net_radio, &mut places.net_port),
        Interface::Station,
    );

    // The lanes of the controller.
    let whole = places.radio_lane.split(Grant::of(of_radio));
    let radio_end = radio::RadioEnd {
        commands: whole.receive,
        ends: whole.raise,
    };
    let radio_up = radio::ControllerEnd {
        commands: whole.send,
        ends: whole.take,
    };
    let radio_tickets = RadioTickets::of(whole.tickets);
    let whole = places.station_lane.split(Grant::of(of_station));
    let station_end = station::RadioEnd {
        commands: whole.receive,
        ends: whole.raise,
    };
    let station_up = station::ControllerEnd {
        commands: whole.send,
        ends: whole.take,
    };
    let station_tickets = StationTickets::of(whole.tickets);
    let whole = places.unit_lane.split(Grant::of(of_units));
    let up = Up::new(RadioUnits {
        desk: UnitDesk::new::<WINDOW, STAGING>(whole.tickets, Shares::constant::<2, 3, 4>()),
        units: whole.send,
        read: whole.take,
    });
    let units = ControllerUnits {
        units: whole.receive,
        read: whole.raise,
    };
    let (asks, answers) = places.desk.split();
    let (ask_curve, curve) = places.curve.split();
    let (secrets, secret_answers) = places.secret.split();
    let (ask_token, token) = places.token.split();
    let (ask_down, release) = places.down.split();
    let told: &'static AtomicWaker = &places.told;
    let desk = places
        .counted
        .write(Exchange::with_notifies(notify(), AtomicWaker::new()));
    let (counted, counts) = desk.split();

    Made {
        level: Start {
            seen,
            link,
            ring,
            at,
            rx,
            book,
            arena,
            table: tx,
            engine: &mut places.engine,
            port: uncached.port,
            air: &mut places.air,
            fragments: &mut places.fragments,
            net: Net(net_radio),
            lanes: Lanes {
                radio: radio_end,
                station: station_end,
                up,
                told,
            },
            counts: Counts(counts),
            notify: notify(),
            identity,
            cap: settings.power_cap,
            first: settings.first.supported(),
            cycles,
            clock,
        },
        session: Session {
            parts,
            link: session_link,
            release,
            policy: session::Policy {
                busy: settings.busy,
                ..session::Policy::vendor(settings.rf_idle)
            },
            cycles,
        },
        controller: Controller {
            program: Program {
                ends: Ends {
                    radio: radio_up,
                    station: station_up,
                    units,
                },
                rest: AtRest {
                    radio: radio_tickets,
                    station: station_tickets,
                    block,
                    link: &mut places.facts,
                    pairwise: &mut places.key,
                    group: &mut places.group,
                    curve: ask_curve,
                    under_the_port: ask_down,
                },
                answers,
                secrets: (secret_answers, ask_token),
                making: &mut places.making,
                rounds: ROUNDS_A_TURN,
                down: Release,
            },
            grounds: Grounds {
                arbiter: &mut places.arbiter,
                machine: &mut places.machine,
                controller: &mut places.controller,
            },
            told,
            level: notify(),
            settings,
            identity,
        },
        curve: (curve, (token, ())),
        asks,
        secrets,
        counted,
        net,
    }
}

impl<T: Table> Session<T> {
    /// The radio's session, which its task awaits for good: the PHY, the sensor's use and Wi-Fi's power and
    /// clocks, everything off until the port asks for its MAC.
    pub fn run(self, timer: &impl Timer) -> impl Future<Output = ()> {
        let Self {
            mut parts,
            mut link,
            mut release,
            policy,
            cycles,
        } = self;
        async move {
            let timer = PhyTimer::new(timer, cycles);
            let mut phy = MaybeUninit::uninit();
            let phy = PhyPlace::place(
                &mut phy,
                &mut parts.radio,
                &mut parts.right,
                &mut parts.bus,
                &timer,
            );
            pinned!(
                session = session::session(
                    session::Radio {
                        place: phy,
                        sensor: TemperatureSensor::take(
                            &mut parts.sensor,
                            &mut parts.sensor_supply
                        ),
                        timer: &timer,
                    },
                    parts.wifi,
                    &mut link,
                    &mut release,
                    &policy,
                    NoopPhyObserver,
                )
            );
            session.await
        }
    }
}

impl<T: Table> Controller<T> {
    /// The radio's controller, which its task awaits for good, over the image's engines and its source of
    /// random octets.
    pub fn run(
        self,
        engines: &mut impl Engines,
        random: &mut impl RandomSource,
        timer: &impl Timer,
    ) -> impl Future<Output = ()> {
        let Self {
            program,
            grounds,
            told,
            level,
            settings,
            identity,
        } = self;
        async move {
            let policies = Policies {
                arbiter: settings.arbiter,
                station: settings.station,
                radio: settings.failing,
            };
            let (events, drops) = (&mut (), &mut ());
            pinned!(
                served = application::serve(
                    program,
                    grounds,
                    (|| settings.config(&identity), &policies),
                    Lending {
                        engines,
                        random,
                        events,
                        drops,
                    },
                    (told, &level),
                    timer,
                    GroupCapacity::<GROUPS>::new(),
                )
            );
            match served.await {}
        }
    }
}

/// Serve the questions for the curve's engine for good.
pub async fn curve(engine: &mut impl CurveEngine, mut answers: CurveAnswers) {
    curve::serve(engine, &mut answers).await
}
