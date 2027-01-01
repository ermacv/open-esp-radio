//! What a program with an access point alone has beside the task of the data's level ([`level`](crate::level)): the task that
//! has the radio's controller, on the application's level, and what an application asks it by.
//!
//! **An application has five ends** ([`Asks`]), one a kind of question, each spent while its question is in work: it
//! asks one thing of a kind at a time by the types, and a halt while its serving is asked for. It sees no lane, no
//! ticket and no proof.
//!
//! **The table of the clients is written where the asker has it** ([`Clients`]): the question lends its place and the
//! answer gives it back, so nothing of its size goes by value, however many clients the composition has places for.
//!
//! **One installation behind the other**, as a [station's](crate::station_alone): the lanes lie in places of the program,
//! and the [radio's stop](program::RadioStop) brings each ticket, block and room home ([`AtRest`]).

use core::convert::Infallible;
use core::future::Future;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::Context;

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange, LetGo};
use oer_portable_memory_placement::{Ground, Occupied};
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BssChannel, Channel, FrameRoom, Ieee80211Capabilities, SignalMetadata, SupportedChannel,
};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, CheckedArbiterPolicy, StationPlaces};
use oer_protocols_ieee80211_core_controller::Controller;
use oer_protocols_ieee80211_core_controller::access_point::{
    AccessPointAlone, AccessPointAsk, AccessPointFailure, AccessPointParts, AccessPointPermissions,
    AccessPointPolicy, AccessPointRefusal, AccessPointRefused, AccessPointTold, Started,
};
use oer_protocols_ieee80211_core_controller::clients::{ClientStands, Clients, Went};
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_controller::permission::kind;
use oer_protocols_ieee80211_core_controller::retry::RetryPolicy;
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPoint, AccessPointPermits, AccessPointRoom, AccessPointTypes, ApConfig, ApDrop,
};
use oer_protocols_ieee80211_core_roles_ap::profile::{ApProfile, ApServes};
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::ResponderAsker;

use crate::access_point::{self, LaneTickets};
use crate::asks::{InWork, Permit, give};
use crate::controller::AccessPointLanes;
use crate::heard::ControllerUnits;
use crate::program::{self, Installed, Path, RadioStopAnswers, Whole};
use crate::radio::{self, RadioTicket};
use crate::secret::{self, Making};

/// Whether an access point took its network; else it comes back, for one runs.
pub type Named<const CLIENTS: usize> = Result<(), ApProfile<CLIENTS>>;
/// What a Start came to, or why the access point did not take it.
pub type ServeEnd = Result<Started, AccessPointRefusal>;

/// Where the network stands, as its application is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NetworkStands {
    /// None runs, and none that was asked for is over.
    None,
    /// It runs on this channel.
    Serves(Channel),
    /// It rests for the station beside it, which seeks its network or moves with it, and serves again by itself. No
    /// failure, and never of an access point that has the radio alone.
    GivesWay,
    /// It is over, and the policy makes another from then on.
    Interrupted {
        why: AccessPointFailure,
        again: Instant,
    },
    /// The policy has no attempt left.
    GivenUp(AccessPointFailure),
}

/// The places of an application's questions, each with that of its answers.
pub struct Desk<'t, const CLIENTS: usize> {
    network: Exchange<ApProfile<CLIENTS>, Named<CLIENTS>>,
    serve: Exchange<(), ServeEnd>,
    halt: Exchange<(), ()>,
    standing: Exchange<(), NetworkStands>,
    clients: Exchange<&'t mut Clients<CLIENTS>, &'t mut Clients<CLIENTS>>,
}

/// The application's ends.
pub struct Asks<'d, 't, const CLIENTS: usize> {
    /// Name the network of the next Start. One that runs is not named anew.
    pub network: Asking<'d, ApProfile<CLIENTS>, Named<CLIENTS>>,
    /// Have it run. It is answered as it does, or as the policy has no attempt left.
    pub serve: Asking<'d, (), ServeEnd>,
    /// End it, every client told, and its Start.
    pub halt: Asking<'d, (), ()>,
    /// Where the network stands, once that is not what was answered last: the last state alone, of those
    /// that came between.
    pub standing: Asking<'d, (), NetworkStands>,
    /// The clients, written into the place that the question lends, once that is not what was answered last.
    pub clients: Asking<'d, &'t mut Clients<CLIENTS>, &'t mut Clients<CLIENTS>>,
}

/// The ends of the task that answers it.
pub struct Answers<'d, 't, const CLIENTS: usize> {
    network: Answering<'d, ApProfile<CLIENTS>, Named<CLIENTS>>,
    serve: Answering<'d, (), ServeEnd>,
    halt: Answering<'d, (), ()>,
    standing: Answering<'d, (), NetworkStands>,
    clients: Answering<'d, &'t mut Clients<CLIENTS>, &'t mut Clients<CLIENTS>>,
}

impl<'t, const CLIENTS: usize> Desk<'t, CLIENTS> {
    /// The places, empty.
    pub const fn new() -> Self {
        Self {
            network: Exchange::new(),
            serve: Exchange::new(),
            halt: Exchange::new(),
            standing: Exchange::new(),
            clients: Exchange::new(),
        }
    }

    /// The application's ends and its answerer's.
    pub fn split(&mut self) -> (Asks<'_, 't, CLIENTS>, Answers<'_, 't, CLIENTS>) {
        let (ask_network, network) = self.network.split();
        let (ask_serve, serve) = self.serve.split();
        let (ask_halt, halt) = self.halt.split();
        let (ask_standing, standing) = self.standing.split();
        let (ask_clients, clients) = self.clients.split();
        (
            Asks {
                network: ask_network,
                serve: ask_serve,
                halt: ask_halt,
                standing: ask_standing,
                clients: ask_clients,
            },
            Answers {
                network,
                serve,
                halt,
                standing,
                clients,
            },
        )
    }
}

impl<const CLIENTS: usize> Default for Desk<'_, CLIENTS> {
    fn default() -> Self {
        Self::new()
    }
}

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
    /// The brands of the radio's lane, of the access point's four and of the units'.
    type OfRadio;
    type OfBss;
    type OfClients;
    type OfQueries;
    type OfWatches;
    type OfUnits;
}

/// The right to ask the curve's engine: the asking end itself, which an operation spends and its answer gives
/// back.
pub type Curve<'p> = Asking<'p, Question<ResponderAsker>, Completion<ResponderAsker>>;
/// The right to have all under the port taken down, the same.
pub type Down<'p, X> = Asking<'p, <X as Composed>::Down, ()>;

/// The access point's types, of a program whose places live for `'p`.
pub struct Types<'p, X, const CLIENTS: usize>(PhantomData<fn() -> X>, PhantomData<&'p ()>);

impl<'p, X: Composed, const CLIENTS: usize> AccessPointTypes for Types<'p, X, CLIENTS> {
    type Tickets = LaneTickets<X::OfBss, X::OfClients, X::OfQueries, X::OfWatches, CLIENTS>;
    type Block = X::Block;
    type Curve = Curve<'p>;
}

pub(crate) type Alone<'r, 'id, 'p, X, const CLIENTS: usize, const EXCHANGES: usize> =
    AccessPointAlone<
        'r,
        'p,
        'id,
        Types<'p, X, CLIENTS>,
        <X as Composed>::Caps,
        <X as Composed>::Meta,
        Path<'id>,
        CLIENTS,
        EXCHANGES,
    >;
type RadiosTicket<X> = RadioTicket<<X as Composed>::OfRadio>;
/// What lies in the place of an access point's permits, for the program's life: its tickets, the blocks of its frames, and
/// the rooms in which its words cross.
pub type PermitsOf<'p, X, const CLIENTS: usize> =
    AccessPointPermits<Types<'p, X, CLIENTS>, <X as Composed>::Caps, CLIENTS>;
/// The handle of that place, which says that all of them are home.
pub type Permits<'p, X, const CLIENTS: usize> = Occupied<'p, PermitsOf<'p, X, CLIENTS>>;
/// What lies in the place of the arbiter.
pub type ArbiterOf<'id, X> = Arbiter<'id, BssChannel<<X as Composed>::Caps>, Path<'id>>;
/// What lies in the place of the access point's machine.
pub type MachineOf<'r, 'p, X, const CLIENTS: usize, const EXCHANGES: usize> =
    AccessPointRoom<'r, 'p, Types<'p, X, CLIENTS>, <X as Composed>::Caps, CLIENTS, EXCHANGES>;
/// What lies in the place of the controller.
pub type ControllerOf<'a, 'r, 'id, 'p, X, const CLIENTS: usize, const EXCHANGES: usize> =
    Controller<'a, 'id, Alone<'r, 'id, 'p, X, CLIENTS, EXCHANGES>, RadiosTicket<X>, Down<'p, X>>;

/// The grounds of one installation's machines, each as large as what lies in it: [`ArbiterOf`],
/// [`MachineOf`] and [`ControllerOf`].
pub struct Grounds<'g, const ARBITER: usize, const MACHINE: usize, const CONTROLLER: usize> {
    pub arbiter: &'g mut Ground<ARBITER>,
    pub machine: &'g mut Ground<MACHINE>,
    pub controller: &'g mut Ground<CONTROLLER>,
}

/// What a controller is made with and leaves whole.
pub struct AtRest<'p, X: Composed, const CLIENTS: usize> {
    pub radio: RadioTickets<RadiosTicket<X>>,
    pub access_point: Occupied<'p, PermitsOf<'p, X, CLIENTS>>,
    /// The right to ask the owner of what is under the port.
    pub under_the_port: Down<'p, X>,
}

/// The controller's ends of the access point's four lanes.
pub type LanesOf<'p, X, const CLIENTS: usize> = access_point::ControllerEnd<
    'p,
    <X as Composed>::OfBss,
    <X as Composed>::OfClients,
    <X as Composed>::OfQueries,
    <X as Composed>::OfWatches,
    <X as Composed>::Block,
    <X as Composed>::Caps,
    CLIENTS,
>;

/// The controller's ends of its lanes.
pub struct Ends<'p, X: Composed, const PEERS: usize, const CLIENTS: usize, const UNITS: usize> {
    pub radio: radio::ControllerEnd<'p, X::OfRadio, SupportedChannel<X::Caps>>,
    pub access_point: LanesOf<'p, X, CLIENTS>,
    pub units: ControllerUnits<'p, X::OfUnits, X::Unit, X::Meta, PEERS, UNITS>,
}

/// The application's numbers.
pub struct Policies<K: Ieee80211Capabilities> {
    /// Checked for beacons of the network's interval.
    pub arbiter: CheckedArbiterPolicy<BssChannel<K>>,
    /// How often a network that failed is started again.
    pub retry: &'static RetryPolicy,
    /// Where the network is.
    pub on: BssChannel<K>,
    /// How often and when a radio that fails is started again.
    pub radio: &'static RadioPolicy,
}

/// Whether the application was told.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Say {
    Told,
    Owed,
}

/// What the application has of one access point.
pub(crate) struct ItsPermits<'id> {
    start: Permit<'id, kind::Start>,
    halt: Permit<'id, kind::Stop>,
}

/// What the task keeps for the application, over all of its controllers: where the network stands, its clients, and
/// what of either was told.
pub struct Book<const CLIENTS: usize> {
    network: NetworkStands,
    say_network: Say,
    clients: Clients<CLIENTS>,
    say_clients: Say,
}

impl<const CLIENTS: usize> Book<CLIENTS> {
    /// No network and nobody.
    const fn nobody() -> Self {
        Self {
            network: NetworkStands::None,
            say_network: Say::Owed,
            clients: Clients::nobody(),
            say_clients: Say::Owed,
        }
    }

    /// The network stands so. One that does not serve has nobody.
    fn stands(&mut self, network: NetworkStands) {
        if network != self.network {
            (self.network, self.say_network) = (network, Say::Owed);
        }
        if !matches!(network, NetworkStands::Serves(_)) && self.clients.go() == Went::Somebody {
            self.say_clients = Say::Owed;
        }
    }

    fn joins(&mut self, at: Index<CLIENTS>, client: ClientStands) {
        self.clients.joins(at, client);
        self.say_clients = Say::Owed;
    }

    fn leaves(&mut self, at: Index<CLIENTS>) {
        self.clients.leaves(at);
        self.say_clients = Say::Owed;
    }
}

/// What the application asks next of the access point.
#[derive(Clone, Copy)]
pub(crate) enum Next {
    Serve,
    Halt,
}

/// What the application asks of an access point, and is told of it.
pub(crate) struct Application<'a, 'p, 't, W, const CLIENTS: usize> {
    answers: &'a mut Answers<'p, 't, CLIENTS>,
    book: &'a mut Book<CLIENTS>,
    curve: &'a mut InWork<'p, Question<ResponderAsker>, Completion<ResponderAsker>>,
    drops: &'a mut W,
}

impl<W, const CLIENTS: usize> Application<'_, '_, '_, W, CLIENTS> {
    /// Have `takes` take the network that is named, if one is, and answer.
    pub(crate) fn names(
        &mut self,
        takes: impl FnOnce(&ApProfile<CLIENTS>) -> Result<(), ApServes>,
        cx: &mut Context<'_>,
    ) {
        if self.answers.network.poll_arrived(cx).is_ready()
            && let Some(reply) = self.answers.network.try_next()
        {
            reply.answer(|profile| {
                let named = takes(&profile);
                (named.map_err(|_| profile), ())
            });
        }
    }
}

impl<'r, 'id, 'p, X, W, S, const CLIENTS: usize, const EXCHANGES: usize>
    program::Application<'id, Alone<'r, 'id, 'p, X, CLIENTS, EXCHANGES>, S>
    for Application<'_, 'p, '_, W, CLIENTS>
where
    X: Composed,
    W: EventSink<ApDrop>,
{
    type Permits = ItsPermits<'id>;
    type Next = Next;

    fn permits(permissions: AccessPointPermissions<'id>) -> ItsPermits<'id> {
        ItsPermits {
            start: Permit::Here(permissions.start),
            halt: Permit::Here(permissions.stop),
        }
    }

    fn asked(&mut self, permits: &ItsPermits<'id>, cx: &mut Context<'_>) -> Option<Next> {
        let mut next = None;
        if permits.start.is_here() && self.answers.serve.poll_arrived(cx).is_ready() {
            next = Some(Next::Serve);
        }
        if permits.halt.is_here() && self.answers.halt.poll_arrived(cx).is_ready() {
            next = Some(Next::Halt);
        }
        next
    }

    fn names<T, D>(
        &mut self,
        controller: &mut Controller<'_, 'id, Alone<'r, 'id, 'p, X, CLIENTS, EXCHANGES>, T, D>,
        cx: &mut Context<'_>,
    ) {
        self.names(|profile| controller.set_profile(profile), cx);
    }

    fn command(permits: &mut ItsPermits<'id>, next: Next) -> Option<AccessPointAsk<'id>> {
        Some(match next {
            Next::Serve => AccessPointAsk::Start(permits.start.take()?),
            Next::Halt => AccessPointAsk::Stop(permits.halt.take()?),
        })
    }

    fn refused(
        &mut self,
        permits: &mut ItsPermits<'id>,
        AccessPointRefused { ask, why }: AccessPointRefused<'id>,
    ) {
        match ask {
            AccessPointAsk::Start(permission) => {
                permits.start = Permit::Here(permission);
                give(&mut self.answers.serve, Err(why));
            }
            // It is refused as all goes down, which ends the network too.
            AccessPointAsk::Stop(permission) => {
                permits.halt = Permit::Here(permission);
                give(&mut self.answers.halt, ());
            }
        }
    }

    fn told(
        &mut self,
        permits: &mut ItsPermits<'id>,
        told: AccessPointTold<'id, CLIENTS>,
        now: Instant,
    ) {
        match told {
            AccessPointTold::Started(permission, end) => {
                permits.start = Permit::Here(permission);
                match end {
                    Started::Serves(on) => self.book.stands(NetworkStands::Serves(on)),
                    Started::GivenUp(why) => self.book.stands(NetworkStands::GivenUp(why)),
                    Started::Replaced => {}
                }
                give(&mut self.answers.serve, Ok(end));
            }
            AccessPointTold::Stopped(permission) => {
                permits.halt = Permit::Here(permission);
                self.book.stands(NetworkStands::None);
                give(&mut self.answers.halt, ());
            }
            AccessPointTold::Serves(on) => self.book.stands(NetworkStands::Serves(on)),
            AccessPointTold::Interrupted { why, again } => {
                self.book.stands(NetworkStands::Interrupted { why, again });
            }
            AccessPointTold::Down { why } => self.book.stands(NetworkStands::GivenUp(why)),
            AccessPointTold::GivesWay => self.book.stands(NetworkStands::GivesWay),
            AccessPointTold::Joined {
                client,
                address,
                security,
            } => {
                let since = now;
                let stands = ClientStands {
                    address,
                    security,
                    since,
                };
                self.book.joins(client, stands);
            }
            AccessPointTold::Left { client, .. } => self.book.leaves(client),
        }
    }

    fn dropped(&mut self, why: ApDrop) {
        self.drops.event(why);
    }

    fn compute(
        &mut self,
        (operation, end): (Operation<'_, ResponderAsker>, Curve<'p>),
        cx: &mut Context<'_>,
    ) {
        self.curve.ask(end, Question::of(operation), cx);
    }

    fn completion(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Option<(Completion<ResponderAsker>, Curve<'p>)> {
        let (came, end) = self.curve.answer(cx)?;
        let completion = came.unwrap_or_else(|LetGo(question)| question.stopped());
        Some((completion, end))
    }

    fn tells(&mut self, cx: &mut Context<'_>) {
        // The next question of either wakes this task.
        if self.answers.standing.poll_arrived(cx).is_ready() && self.book.say_network == Say::Owed {
            give(&mut self.answers.standing, self.book.network);
            self.book.say_network = Say::Told;
        }
        if self.answers.clients.poll_arrived(cx).is_ready()
            && self.book.say_clients == Say::Owed
            && let Some(reply) = self.answers.clients.try_next()
        {
            reply.answer(|place| {
                self.book.clients.write_to(place);
                (place, ())
            });
            self.book.say_clients = Say::Told;
        }
    }
}

/// What a program keeps of its access point over the installations.
pub(crate) struct Kept<
    'a,
    'p,
    't,
    W,
    F,
    K: Ieee80211Capabilities,
    const CLIENTS: usize,
    const MACHINE: usize,
> {
    answers: &'a mut Answers<'p, 't, CLIENTS>,
    book: &'a mut Book<CLIENTS>,
    /// It goes on over a turn, and never over an installation: that retires with its end.
    curve: InWork<'p, Question<ResponderAsker>, Completion<ResponderAsker>>,
    drops: &'a mut W,
    machine: &'a mut Ground<MACHINE>,
    config: F,
    retry: &'static RetryPolicy,
    on: &'a BssChannel<K>,
}

impl<'a, 'p, 't, W, F, K, const CLIENTS: usize, const MACHINE: usize>
    Kept<'a, 'p, 't, W, F, K, CLIENTS, MACHINE>
where
    K: Ieee80211Capabilities,
    F: Fn() -> ApConfig<K>,
{
    pub(crate) fn new(
        (answers, book): (
            &'a mut Answers<'p, 't, CLIENTS>,
            &'a mut MaybeUninit<Book<CLIENTS>>,
        ),
        drops: &'a mut W,
        machine: &'a mut Ground<MACHINE>,
        config: F,
        (retry, on): (&'static RetryPolicy, &'a BssChannel<K>),
    ) -> Self {
        Self {
            answers,
            book: book.write(Book::nobody()),
            curve: InWork::Nothing,
            drops,
            machine,
            config,
            retry,
            on,
        }
    }

    /// The access point of the next installation, of what rests, and what the application asks of it.
    pub(crate) fn makes<'r, X: Composed<Caps = K>, const EXCHANGES: usize>(
        &'r mut self,
        permits: Permits<'p, X, CLIENTS>,
    ) -> (
        AccessPointParts<'r, 'p, Types<'p, X, CLIENTS>, K, CLIENTS, EXCHANGES>,
        Application<'r, 'p, 't, W, CLIENTS>,
    ) {
        let place: &mut MaybeUninit<MachineOf<'_, 'p, X, CLIENTS, EXCHANGES>> = self.machine.lay();
        let parts = AccessPointParts {
            machine: AccessPoint::build(place, (self.config)(), permits),
            policy: AccessPointPolicy {
                retry: self.retry,
                on: *self.on,
            },
        };
        let application = Application {
            answers: self.answers,
            book: self.book,
            curve: &mut self.curve,
            drops: self.drops,
        };
        (parts, application)
    }

    /// The installation is over.
    pub(crate) fn is_over(&mut self) {
        self.book.stands(NetworkStands::None);
    }
}

/// The program of an access point.
struct Alones<
    'a,
    'p,
    't,
    X: Composed,
    W,
    F,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
    const MACHINE: usize,
> {
    ends: &'a mut Ends<'p, X, PEERS, CLIENTS, UNITS>,
    kept: Kept<'a, 'p, 't, W, F, X::Caps, CLIENTS, MACHINE>,
}

impl<
    'p,
    't,
    X,
    W,
    F,
    S,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
    const MACHINE: usize,
> program::Program<'p, S> for Alones<'_, 'p, 't, X, W, F, PEERS, CLIENTS, EXCHANGES, UNITS, MACHINE>
where
    X: Composed,
    W: EventSink<ApDrop>,
    F: Fn() -> ApConfig<X::Caps>,
{
    type Channel = BssChannel<X::Caps>;
    type OfRadio = X::OfRadio;
    /// Its machine has nothing to say.
    type Event = Infallible;
    type Rest = Permits<'p, X, CLIENTS>;
    type Roles<'r, 'id>
        = Alone<'r, 'id, 'p, X, CLIENTS, EXCHANGES>
    where
        Self: 'r,
        'id: 'r;
    type Lanes<'r, 'id>
        = AccessPointLanes<
        'r,
        'p,
        X::OfRadio,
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
        = Application<'r, 'p, 't, W, CLIENTS>
    where
        Self: 'r,
        'id: 'r;

    fn installs<'r, 'id>(
        &'r mut self,
        // It has no stay on another channel: the places of a station's are left.
        _places: StationPlaces<'id, Path<'id>>,
        permits: Permits<'p, X, CLIENTS>,
    ) -> Installed<
        AccessPointParts<'r, 'p, Types<'p, X, CLIENTS>, X::Caps, CLIENTS, EXCHANGES>,
        Self::Lanes<'r, 'id>,
        Application<'r, 'p, 't, W, CLIENTS>,
    >
    where
        'id: 'r,
    {
        let (parts, application) = self.kept.makes::<X, EXCHANGES>(permits);
        Installed {
            parts,
            lanes: AccessPointLanes {
                radio: &mut self.ends.radio,
                access_point: &mut self.ends.access_point,
                units: &mut self.ends.units,
            },
            application,
        }
    }

    fn rests<'r, 'id>(permits: Permits<'p, X, CLIENTS>) -> Permits<'p, X, CLIENTS>
    where
        Self: 'r,
        'id: 'r,
    {
        permits
    }

    fn is_over(&mut self) {
        self.kept.is_over();
    }
}

/// What the task has for the program's life beside its machines' grounds.
pub struct Program<
    'l,
    'p,
    't,
    X: Composed,
    const PEERS: usize,
    const CLIENTS: usize,
    const UNITS: usize,
> {
    /// The task's future borrows these and the answers, which are the most of it: they stay where they were made.
    pub ends: &'l mut Ends<'p, X, PEERS, CLIENTS, UNITS>,
    pub answers: &'l mut Answers<'p, 't, CLIENTS>,
    pub stop: &'l mut RadioStopAnswers<'p>,
    pub rest: AtRest<'p, X, CLIENTS>,
    /// The questions for a network's secret ([`secret`]), and the right to ask the curve's engine for it.
    pub secrets: (secret::Answers<'p>, secret::Curve<'p>),
    /// Where the secret that is made lies meanwhile.
    pub making: &'p mut MaybeUninit<Making<'p>>,
    /// Where the task keeps what it tells of the network and its clients.
    pub book: &'p mut MaybeUninit<Book<CLIENTS>>,
    /// How many rounds of a pre-shared key a turn of the task takes: what its engine takes for them holds off the
    /// others of its level.
    pub rounds: RoundsATurn,
    /// What the owner of all under the port is asked, to take it down.
    pub down: X::Down,
}

/// What each turn is lent for the program's life.
pub struct Lent<'t, E, G, W> {
    pub engines: &'t mut E,
    pub random: &'t mut G,
    /// Why the access point's machine dropped a frame.
    pub drops: &'t mut W,
}

/// Serve the application for good: one installation behind the other, each until the application stops it.
///
/// `config` is what each access point is built of. This task is told by `told` of what goes up its lanes, and
/// tells the data's level by `level`.
pub fn serve<
    'a,
    'p,
    't,
    X,
    E,
    G,
    W,
    const PEERS: usize,
    const CLIENTS: usize,
    const EXCHANGES: usize,
    const UNITS: usize,
    const ARBITER: usize,
    const MACHINE: usize,
    const CONTROLLER: usize,
>(
    program: Program<'a, 'p, 't, X, PEERS, CLIENTS, UNITS>,
    grounds: Grounds<'a, ARBITER, MACHINE, CONTROLLER>,
    (config, policies): (impl Fn() -> ApConfig<X::Caps>, &'a Policies<X::Caps>),
    lent: Lent<'a, E, G, W>,
    (told, level): (&impl QueueNotify, &impl QueueNotify),
    timer: &impl Timer,
    _exchanges: ExchangesAtOnce<EXCHANGES>,
) -> impl Future<Output = Infallible>
where
    X: Composed,
    E: Engines,
    G: RandomSource,
    W: EventSink<ApDrop>,
{
    let Program {
        ends,
        answers,
        stop,
        rest:
            AtRest {
                radio,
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
        Alones::<'_, '_, '_, X, W, _, PEERS, CLIENTS, EXCHANGES, UNITS, MACHINE> {
            ends,
            kept: Kept::new(
                (answers, book),
                lent.drops,
                grounds.machine,
                config,
                (policies.retry, &policies.on),
            ),
        },
        program::AtRest {
            radio,
            roles: permits,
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
            events: (),
        },
        (told, level),
        timer,
    )
}

/// How many exchanges of SAE an access point has places for at once.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExchangesAtOnce<const EXCHANGES: usize>;
