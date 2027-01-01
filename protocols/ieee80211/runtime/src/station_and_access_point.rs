//! What a program with a station and an access point on one radio has beside the task of the data's level
//! ([`level`](crate::level)): the task that has the radio's controller, on the application's level.
//!
//! An application asks each role as it asks one that has the radio alone ([`station`], [`access_point`]), and the radio's
//! [stop](crate::program::RadioStop) ends both. What is a role's here is that role's own, made of the same parts: this joins
//! them, and decides nothing.
//!
//! **No question is lost beside another.** A turn of the controller takes one command, so of two that came together the
//! station's goes first, and the access point's lies in its place until the next turn, which that command raises. The
//! permission of a question is out while it is in work, so the station's next one does not go before it either.
//!
//! The access point serves where the station's network is, and [gives way](access_point::NetworkStands::GivesWay) while the
//! station goes there.

use core::convert::Infallible;
use core::future::Future;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::Context;

use oer_portable_crypto_contracts_engine::curve::Operation;
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_placement::Ground;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BssChannel, FrameRoom, Ieee80211Capabilities, SignalMetadata, SupportedChannel,
};
use oer_protocols_ieee80211_core_arbiter::{CheckedArbiterPolicy, StationPlaces};
use oer_protocols_ieee80211_core_controller::access_point::AccessPointRefused;
use oer_protocols_ieee80211_core_controller::both::{Both, BothDropped, Each, Of};
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_controller::retry::RetryPolicy;
use oer_protocols_ieee80211_core_controller::station::{StationPolicy, StationRefused};
use oer_protocols_ieee80211_core_controller::{Controller, Roles};
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_ap::machine::{ApConfig, ApDrop};
use oer_protocols_ieee80211_core_roles_sta::events::StaEvent;
use oer_protocols_ieee80211_core_roles_sta::machine::{GroupCapacity, StaConfig, StaRxError};
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::ResponderAsker;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;

use crate::access_point_alone::{self as access_point, ExchangesAtOnce};
use crate::controller::BothLanes;
use crate::heard::ControllerUnits;
use crate::program::{self, Installed, Path, RadioStopAnswers, Whole};
use crate::radio::{self, RadioTicket};
use crate::secret::{self, Making};
use crate::station::ControllerEnd as StationEnd;
use crate::station_alone::application as station;

/// What a composition is over: the types that its controller's side names.
pub trait Composed: 'static {
    /// The capabilities of its port.
    type Caps: Ieee80211Capabilities;
    /// A block of the port's transmit side.
    type Block: FrameRoom;
    /// A received frame, lent.
    type Unit: AsRef<[u8]>;
    /// The evidence of one.
    type Meta: SignalMetadata;
    /// What the owner of all that is under the port is asked, to take it down.
    type Down: Copy;
    /// The brands of the radio's lane, of the station's, of the access point's four and of the units'.
    type OfRadio;
    type OfStation;
    type OfBss;
    type OfClients;
    type OfQueries;
    type OfWatches;
    type OfUnits;
}

/// What the station of the composition `X` is over.
pub struct ItsStation<X>(PhantomData<fn() -> X>);
impl<X: Composed> station::Composed for ItsStation<X> {
    type Channel = BssChannel<X::Caps>;
    type Block = X::Block;
    type Unit = X::Unit;
    type Meta = X::Meta;
    type Down = X::Down;
    type OfRadio = X::OfRadio;
    type OfStation = X::OfStation;
    type OfUnits = X::OfUnits;
}

/// What its access point is over.
pub struct ItsAccessPoint<X>(PhantomData<fn() -> X>);
impl<X: Composed> access_point::Composed for ItsAccessPoint<X> {
    type Caps = X::Caps;
    type Block = X::Block;
    type Unit = X::Unit;
    type Meta = X::Meta;
    type Down = X::Down;
    type OfRadio = X::OfRadio;
    type OfBss = X::OfBss;
    type OfClients = X::OfClients;
    type OfQueries = X::OfQueries;
    type OfWatches = X::OfWatches;
    type OfUnits = X::OfUnits;
}

type Two<'r, 'id, 'p, X, const CLIENTS: usize, const EXCHANGES: usize> = Both<
    'r,
    'p,
    'id,
    station::Types<'id, 'p, ItsStation<X>>,
    access_point::Types<'p, ItsAccessPoint<X>, CLIENTS>,
    <X as Composed>::Caps,
    CLIENTS,
    EXCHANGES,
>;

/// What lies in the place of the station's machine.
pub type StationOf<'r, 'id, 'p, X> = station::MachineOf<'r, 'id, 'p, ItsStation<X>>;
/// What lies in the place of the access point's.
pub type AccessPointOf<'r, 'p, X, const CLIENTS: usize, const EXCHANGES: usize> =
    access_point::MachineOf<'r, 'p, ItsAccessPoint<X>, CLIENTS, EXCHANGES>;
/// What lies in the place of the arbiter.
pub type ArbiterOf<'id, X> = station::ArbiterOf<'id, ItsStation<X>>;
/// What lies in the place of the controller.
pub type ControllerOf<'a, 'r, 'id, 'p, X, const CLIENTS: usize, const EXCHANGES: usize> =
    Controller<
        'a,
        'id,
        Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES>,
        RadioTicket<<X as Composed>::OfRadio>,
        station::Down<'p, ItsStation<X>>,
    >;

/// The grounds of one installation's machines, each as large as what lies in it: [`ArbiterOf`], [`StationOf`],
/// [`AccessPointOf`] and [`ControllerOf`].
pub struct Grounds<
    'g,
    const ARBITER: usize,
    const STATION: usize,
    const ACCESS_POINT: usize,
    const CONTROLLER: usize,
> {
    pub arbiter: &'g mut Ground<ARBITER>,
    pub station: &'g mut Ground<STATION>,
    pub access_point: &'g mut Ground<ACCESS_POINT>,
    pub controller: &'g mut Ground<CONTROLLER>,
}

/// What a controller is made with and leaves whole.
pub struct AtRest<'p, X: Composed, const CLIENTS: usize> {
    pub radio: RadioTickets<RadioTicket<X::OfRadio>>,
    pub station: station::Rest<'p, ItsStation<X>>,
    pub access_point: access_point::Permits<'p, ItsAccessPoint<X>, CLIENTS>,
    /// The right to ask the owner of what is under the port.
    pub under_the_port: station::Down<'p, ItsStation<X>>,
}

/// The controller's ends of its lanes.
pub struct Ends<'p, X: Composed, const PEERS: usize, const CLIENTS: usize, const UNITS: usize> {
    pub radio: radio::ControllerEnd<'p, X::OfRadio, SupportedChannel<X::Caps>>,
    pub station: StationEnd<'p, X::OfStation, X::Block, X::Caps>,
    pub access_point: access_point::LanesOf<'p, ItsAccessPoint<X>, CLIENTS>,
    /// The received frames of both: their controllers stand on one level.
    pub units: ControllerUnits<'p, X::OfUnits, X::Unit, X::Meta, PEERS, UNITS>,
}

/// The ends of the task that answers the application, of each role.
pub struct Answers<'d, 't, K, const CLIENTS: usize> {
    pub station: station::Answers<'d, K>,
    pub access_point: access_point::Answers<'d, 't, CLIENTS>,
}

/// The application's numbers.
pub struct Policies<K: Ieee80211Capabilities> {
    /// Checked for beacons of our network's interval: a stay of the station's on another channel goes between two.
    pub arbiter: CheckedArbiterPolicy<BssChannel<K>>,
    pub station: StationPolicy,
    /// How often our network is started again when it failed.
    pub retry: &'static RetryPolicy,
    /// Where it is while the station has no link.
    pub on: BssChannel<K>,
    /// How often and when a radio that fails is started again.
    pub radio: &'static RadioPolicy,
}

/// What the application asks next, and of whom.
type Next = Of<station::Next, access_point::Next>;
type Permits<'id> = Each<station::Permits<'id>, access_point::ItsPermits<'id>>;

/// What the application asks of both, and is told of them.
struct Application<'a, 'p, 't, X: Composed, V, W, const CLIENTS: usize> {
    station: station::Application<'a, 'p, ItsStation<X>, V>,
    access_point: access_point::Application<'a, 'p, 't, W, CLIENTS>,
}

/// A role's own side of what the application asks, over the roles `R` that a radio with it alone would have.
macro_rules! of {
    (station, $function:ident ( $($argument:expr),* )) => {
        <station::Application<'_, 'p, ItsStation<X>, V> as program::Application<
            'id,
            station::Alone<'r, 'id, 'p, ItsStation<X>>,
            S,
        >>::$function($($argument),*)
    };
    (access_point, $function:ident ( $($argument:expr),* )) => {
        <access_point::Application<'_, 'p, '_, W, CLIENTS> as program::Application<
            'id,
            access_point::Alone<'r, 'id, 'p, ItsAccessPoint<X>, CLIENTS, EXCHANGES>,
            S,
        >>::$function($($argument),*)
    };
}

impl<'r, 'id, 'p, X, V, W, S, const CLIENTS: usize, const EXCHANGES: usize>
    program::Application<'id, Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES>, S>
    for Application<'_, 'p, '_, X, V, W, CLIENTS>
where
    X: Composed,
    V: EventSink<StaRxError<S>>,
    W: EventSink<ApDrop>,
    S: Copy,
{
    type Permits = Permits<'id>;
    type Next = Next;

    fn permits(
        permissions: <Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES> as Roles<'id>>::Permissions,
    ) -> Permits<'id> {
        Each {
            station: of!(station, permits(permissions.station)),
            access_point: of!(access_point, permits(permissions.access_point)),
        }
    }

    fn asked(&mut self, permits: &Permits<'id>, cx: &mut Context<'_>) -> Option<Next> {
        // Both are looked at, for each has this task as the one that its next question wakes.
        let station = of!(station, asked(&mut self.station, &permits.station, cx));
        let access_point = of!(
            access_point,
            asked(&mut self.access_point, &permits.access_point, cx)
        );
        station
            .map(Of::Station)
            .or_else(|| access_point.map(Of::AccessPoint))
    }

    fn command(
        &mut self,
        permits: &mut Permits<'id>,
        next: Next,
        takes: impl FnOnce(
            <Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES> as Roles<'id>>::Ask<'_>,
        ) -> Result<(), Of<StationRefused<'id>, AccessPointRefused<'id>>>,
    ) -> Option<Result<(), Of<StationRefused<'id>, AccessPointRefused<'id>>>> {
        // Each role asks for its own command, and what the controller said of it is said of both.
        match next {
            Of::Station(next) => {
                let mut refused = None;
                let taken = of!(
                    station,
                    command(&mut self.station, &mut permits.station, next, |ask| {
                        refused = Some(takes(Of::Station(ask)));
                        Ok(())
                    })
                );
                taken.and(refused)
            }
            Of::AccessPoint(next) => {
                let mut refused = None;
                let taken = of!(
                    access_point,
                    command(
                        &mut self.access_point,
                        &mut permits.access_point,
                        next,
                        |ask| {
                            refused = Some(takes(Of::AccessPoint(ask)));
                            Ok(())
                        }
                    )
                );
                taken.and(refused)
            }
        }
    }

    fn refused(
        &mut self,
        permits: &mut Permits<'id>,
        refused: <Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES> as Roles<'id>>::Refused,
    ) {
        match refused {
            Of::Station(refused) => of!(
                station,
                refused(&mut self.station, &mut permits.station, refused)
            ),
            Of::AccessPoint(refused) => of!(
                access_point,
                refused(&mut self.access_point, &mut permits.access_point, refused)
            ),
        }
    }

    fn told(
        &mut self,
        permits: &mut Permits<'id>,
        told: <Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES> as Roles<'id>>::Told,
        now: Instant,
    ) {
        match told {
            Of::Station(told) => of!(
                station,
                told(&mut self.station, &mut permits.station, told, now)
            ),
            Of::AccessPoint(told) => of!(
                access_point,
                told(&mut self.access_point, &mut permits.access_point, told, now)
            ),
        }
    }

    fn dropped(&mut self, why: BothDropped<S>) {
        match why {
            BothDropped::Station(why) => of!(station, dropped(&mut self.station, why)),
            BothDropped::AccessPoint(why) => {
                of!(access_point, dropped(&mut self.access_point, why));
            }
            BothDropped::Each(station, access_point) => {
                of!(station, dropped(&mut self.station, station));
                of!(access_point, dropped(&mut self.access_point, access_point));
            }
        }
    }

    fn compute(
        &mut self,
        operation: Of<
            (Operation<'_, StationAsker>, station::Curve<'p>),
            (Operation<'_, ResponderAsker>, access_point::Curve<'p>),
        >,
        cx: &mut Context<'_>,
    ) {
        match operation {
            Of::Station(operation) => {
                of!(station, compute(&mut self.station, operation, cx));
            }
            Of::AccessPoint(operation) => {
                of!(access_point, compute(&mut self.access_point, operation, cx));
            }
        }
    }

    fn completion(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Option<<Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES> as Roles<'id>>::Completion> {
        if let Some(completion) = of!(station, completion(&mut self.station, cx)) {
            return Some(Of::Station(completion));
        }
        of!(access_point, completion(&mut self.access_point, cx)).map(Of::AccessPoint)
    }

    fn tells(&mut self, cx: &mut Context<'_>) {
        of!(station, tells(&mut self.station, cx));
        of!(access_point, tells(&mut self.access_point, cx));
    }
}

/// The program of both.
struct Pair<
    'a,
    'p,
    't,
    X: Composed,
    V,
    W,
    F,
    G,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
    const GROUPS: usize,
    const STATION: usize,
    const ACCESS_POINT: usize,
> {
    ends: &'a mut Ends<'p, X, PEERS, CLIENTS, UNITS>,
    station: station::Kept<'a, 'p, ItsStation<X>, V, F, GROUPS, STATION>,
    access_point: access_point::Kept<'a, 'p, 't, W, G, X::Caps, CLIENTS, ACCESS_POINT>,
}

impl<
    'p,
    't,
    X,
    V,
    W,
    F,
    G,
    S,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
    const GROUPS: usize,
    const STATION: usize,
    const ACCESS_POINT: usize,
> program::Program<'p, S>
    for Pair<
        '_,
        'p,
        't,
        X,
        V,
        W,
        F,
        G,
        PEERS,
        CLIENTS,
        EXCHANGES,
        UNITS,
        GROUPS,
        STATION,
        ACCESS_POINT,
    >
where
    X: Composed,
    V: EventSink<StaRxError<S>>,
    W: EventSink<ApDrop>,
    F: Fn() -> StaConfig<BssChannel<X::Caps>>,
    G: Fn() -> ApConfig<X::Caps>,
    S: Copy,
{
    type Channel = BssChannel<X::Caps>;
    type OfRadio = X::OfRadio;
    type Event = StaEvent;
    type Rest = Each<
        station::Rest<'p, ItsStation<X>>,
        access_point::Permits<'p, ItsAccessPoint<X>, CLIENTS>,
    >;
    type Roles<'r, 'id>
        = Two<'r, 'id, 'p, X, CLIENTS, EXCHANGES>
    where
        Self: 'r,
        'id: 'r;
    type Lanes<'r, 'id>
        = BothLanes<
        'r,
        'p,
        X::OfRadio,
        X::OfStation,
        X::OfBss,
        X::OfClients,
        X::OfQueries,
        X::OfWatches,
        X::OfUnits,
        X::Block,
        X::Caps,
        X::Unit,
        X::Meta,
        PEERS,
        CLIENTS,
        UNITS,
    >
    where
        Self: 'r,
        'id: 'r;
    type Application<'r, 'id>
        = Application<'r, 'p, 't, X, V, W, CLIENTS>
    where
        Self: 'r,
        'id: 'r;

    fn installs<'r, 'id>(
        &'r mut self,
        places: StationPlaces<'id, Path<'id>>,
        rest: Self::Rest,
    ) -> Installed<
        <Self::Roles<'r, 'id> as Roles<'id>>::Parts,
        Self::Lanes<'r, 'id>,
        Self::Application<'r, 'id>,
    >
    where
        'id: 'r,
    {
        let (station, its) = self.station.makes(places, rest.station);
        let (access_point, own) = self
            .access_point
            .makes::<ItsAccessPoint<X>, EXCHANGES>(rest.access_point);
        Installed {
            parts: Each {
                station,
                access_point,
            },
            lanes: BothLanes {
                radio: &mut self.ends.radio,
                station: &mut self.ends.station,
                access_point: &mut self.ends.access_point,
                units: &mut self.ends.units,
            },
            application: Application {
                station: its,
                access_point: own,
            },
        }
    }

    fn rests<'r, 'id>(permits: <Self::Roles<'r, 'id> as Roles<'id>>::Permits) -> Self::Rest
    where
        Self: 'r,
        'id: 'r,
    {
        Each {
            station: station::Rest::of(permits.station),
            access_point: permits.access_point,
        }
    }

    fn is_over(&mut self) {
        self.station.is_over();
        self.access_point.is_over();
    }
}

/// What the task has for the program's life beside its machines' grounds.
pub struct Program<
    'a,
    'p,
    't,
    X: Composed,
    const PEERS: usize,
    const CLIENTS: usize,
    const UNITS: usize,
> {
    /// The task's future borrows these and the answers, which are the most of it: they stay where they were made.
    pub ends: &'a mut Ends<'p, X, PEERS, CLIENTS, UNITS>,
    pub answers: &'a mut Answers<'p, 't, X::Caps, CLIENTS>,
    pub stop: &'a mut RadioStopAnswers<'p>,
    pub rest: AtRest<'p, X, CLIENTS>,
    /// The questions for a network's secret ([`secret`]), of either role's, one behind the other, and the right to ask the
    /// curve's engine for it.
    pub secrets: (secret::Answers<'p>, secret::Curve<'p>),
    /// Where the secret that is made lies meanwhile.
    pub making: &'p mut MaybeUninit<Making<'p>>,
    /// Where the task keeps what it tells of our network and its clients.
    pub book: &'p mut MaybeUninit<access_point::Book<CLIENTS>>,
    /// How many rounds of a pre-shared key a turn of the task takes: what its engine takes for them holds off the
    /// others of its level.
    pub rounds: RoundsATurn,
    /// What the owner of all under the port is asked, to take it down.
    pub down: X::Down,
}

/// What each turn is lent for the program's life.
pub struct Lent<'t, E, G, R, V, W> {
    pub engines: &'t mut E,
    pub random: &'t mut G,
    /// What the station's machine reports.
    pub events: &'t mut R,
    /// Why each role dropped a frame.
    pub drops: Each<&'t mut V, &'t mut W>,
}

/// The places for group keys of the station, and those for exchanges of SAE of the access point.
pub type Capacity<const GROUPS: usize, const EXCHANGES: usize> =
    Each<GroupCapacity<GROUPS>, ExchangesAtOnce<EXCHANGES>>;

/// Serve the application for good: one installation behind the other, each until the application stops the radio.
///
/// `config` is what the roles of each installation are built of. This task is told by `told` of what goes up its lanes, and
/// tells the data's level by `level`.
pub fn serve<
    'a,
    'p,
    't,
    X,
    E,
    G,
    R,
    V,
    W,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
    const GROUPS: usize,
    const ARBITER: usize,
    const STATION: usize,
    const ACCESS_POINT: usize,
    const CONTROLLER: usize,
>(
    program: Program<'a, 'p, 't, X, PEERS, CLIENTS, UNITS>,
    grounds: Grounds<'a, ARBITER, STATION, ACCESS_POINT, CONTROLLER>,
    (config, policies): (
        Each<impl Fn() -> StaConfig<BssChannel<X::Caps>>, impl Fn() -> ApConfig<X::Caps>>,
        &'a Policies<X::Caps>,
    ),
    lent: Lent<'a, E, G, R, V, W>,
    (told, level): (&impl QueueNotify, &impl QueueNotify),
    timer: &impl Timer,
    _capacity: Capacity<GROUPS, EXCHANGES>,
) -> impl Future<Output = Infallible>
where
    X: Composed,
    E: Engines,
    G: RandomSource,
    R: EventSink<StaEvent>,
    V: EventSink<StaRxError<E::Stop>>,
    W: EventSink<ApDrop>,
{
    let Program {
        ends,
        answers,
        stop,
        rest:
            AtRest {
                radio,
                station: its,
                access_point: permits,
                under_the_port,
            },
        secrets: (secrets, token_curve),
        making,
        book,
        rounds,
        down,
    } = program;
    program::serve(
        Pair::<
            '_,
            '_,
            '_,
            X,
            V,
            W,
            _,
            _,
            PEERS,
            CLIENTS,
            EXCHANGES,
            UNITS,
            GROUPS,
            STATION,
            ACCESS_POINT,
        > {
            ends,
            station: station::Kept::new(
                &mut answers.station,
                lent.drops.station,
                grounds.station,
                config.station,
                &policies.station,
            ),
            access_point: access_point::Kept::new(
                (&mut answers.access_point, book),
                lent.drops.access_point,
                grounds.access_point,
                config.access_point,
                (policies.retry, &policies.on),
            ),
        },
        program::AtRest {
            radio,
            roles: Each {
                station: its,
                access_point: permits,
            },
            under_the_port,
        },
        Whole {
            arbiter: grounds.arbiter,
            controller: grounds.controller,
            stop,
            secrets: making.write(Making::new(secrets, token_curve, rounds)),
            down,
            policy: &policies.arbiter,
            failing: policies.radio,
        },
        program::Lent {
            engines: lent.engines,
            random: lent.random,
            events: lent.events,
        },
        (told, level),
        timer,
    )
}
