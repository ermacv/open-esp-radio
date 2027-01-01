//! What a program with an access point alone has beside the task of the data's level ([`level`](crate::level)): the task that
//! has the radio's controller, on the application's level, and what an application asks it by.
//!
//! **An application has six ends** ([`Asks`]), one a kind of question, each spent while its question is in work: it
//! asks one thing of a kind at a time by the types, and a halt while its serving is asked for. It sees no lane, no
//! ticket and no proof.
//!
//! **The table of the clients is written where the asker has it** ([`Clients`]): the question lends its place and the
//! answer gives it back, so nothing of its size goes by value, however many clients the composition has places for.
//!
//! **One installation behind the other**, as a [station's](crate::station_alone): the lanes lie in places of the program,
//! and a stop brings each ticket, block and room home ([`AtRest`]).

use core::convert::Infallible;
use core::future::{Future, pending, poll_fn};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::{Context, Poll};

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange, LetGo};
use oer_portable_memory_placement::{Ground, Occupied, pinned};
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee80211_contracts_lower_mac::{
    ArbiterPool, BssChannel, Channel, FrameRoom, Ieee80211Capabilities, Signal, SignalMetadata,
    SupportedChannel,
};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, CheckedArbiterPolicy};
use oer_protocols_ieee80211_core_controller::access_point::{
    AccessPointAlone, AccessPointAsk, AccessPointFailure, AccessPointParts, AccessPointPolicy,
    AccessPointRefusal, AccessPointRefused, AccessPointTold, Started,
};
use oer_protocols_ieee80211_core_controller::clients::{ClientStands, Clients, Went};
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_controller::permission::kind;
use oer_protocols_ieee80211_core_controller::retry::RetryPolicy;
use oer_protocols_ieee80211_core_controller::{Command, Controller, Permissions, Retired};
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPoint, AccessPointPermits, AccessPointRoom, AccessPointTypes, ApConfig, ApDrop,
};
use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::ResponderAsker;
use oer_protocols_radio_contracts_installation::{Child, LocalId, Root, branded};

use crate::access_point::{self, LaneTickets};
use crate::asks::{InWork, Permit, give, woken_or};
use crate::controller::{Above, AccessPointLanes, Beside, turn};
use crate::heard::ControllerUnits;
use crate::radio::{self, RadioTicket};
use crate::secret::{self, Making};
use crate::turns::give_way;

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
    stop: Exchange<(), ()>,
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
    /// End the installation, and take down all that is under the port. The network it was named is forgotten
    /// with it: the next installation is as the first, and is named one before a Start.
    pub stop: Asking<'d, (), ()>,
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
    stop: Answering<'d, (), ()>,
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
            stop: Exchange::new(),
            standing: Exchange::new(),
            clients: Exchange::new(),
        }
    }

    /// The application's ends and its answerer's.
    pub fn split(&mut self) -> (Asks<'_, 't, CLIENTS>, Answers<'_, 't, CLIENTS>) {
        let (ask_network, network) = self.network.split();
        let (ask_serve, serve) = self.serve.split();
        let (ask_halt, halt) = self.halt.split();
        let (ask_stop, stop) = self.stop.split();
        let (ask_standing, standing) = self.standing.split();
        let (ask_clients, clients) = self.clients.split();
        (
            Asks {
                network: ask_network,
                serve: ask_serve,
                halt: ask_halt,
                stop: ask_stop,
                standing: ask_standing,
                clients: ask_clients,
            },
            Answers {
                network,
                serve,
                halt,
                stop,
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

/// The pools of the controller's installation: the arbiter's alone.
type Pools = (ArbiterPool, ());
type Installation<'id> = Root<LocalId<'id>>;
type Path<'id> = Child<Installation<'id>, 0>;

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

type Alone<'r, 'id, 'p, X, const CLIENTS: usize, const EXCHANGES: usize> = AccessPointAlone<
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
type Permits<'p, X, const CLIENTS: usize> = Occupied<'p, PermitsOf<'p, X, CLIENTS>>;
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
type LanesOf<'p, X, const CLIENTS: usize> = access_point::ControllerEnd<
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

/// What the application has of one controller.
struct Side<'id> {
    start: Permit<'id, kind::Start>,
    halt: Permit<'id, kind::Stop>,
    stop: Permit<'id, kind::Shutdown>,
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

/// What the application asks next.
#[derive(Clone, Copy)]
enum Next {
    Nothing,
    Serve,
    Halt,
    Stop,
}

/// Whether the controller goes on.
enum Life<'id, 'p, X: Composed, const CLIENTS: usize> {
    Serves,
    Retired(Retired<'id, RadiosTicket<X>, Permits<'p, X, CLIENTS>, Down<'p, X>>),
}

/// The application's level around the controller, for one turn.
struct Around<'a, 'c, 'd, 't, 'p, 'id, X: Composed, W, const CLIENTS: usize> {
    answers: &'a mut Answers<'d, 't, CLIENTS>,
    side: &'a mut Side<'id>,
    book: &'a mut Book<CLIENTS>,
    next: Next,
    curve: &'a mut InWork<'p, Question<ResponderAsker>, Completion<ResponderAsker>>,
    under: &'a mut InWork<'p, X::Down, ()>,
    down: X::Down,
    drops: &'a mut W,
    life: &'a mut Life<'id, 'p, X, CLIENTS>,
    now: Instant,
    cx: &'a mut Context<'c>,
}

impl<'r, 'id, 'p, X, W, S, const CLIENTS: usize, const EXCHANGES: usize>
    Above<'id, Alone<'r, 'id, 'p, X, CLIENTS, EXCHANGES>, RadiosTicket<X>, S>
    for Around<'_, '_, '_, '_, 'p, 'id, X, W, CLIENTS>
where
    X: Composed,
    W: EventSink<ApDrop>,
{
    type Down = Down<'p, X>;

    fn command(&mut self) -> Option<Command<'id, AccessPointAsk<'id>>> {
        Some(match core::mem::replace(&mut self.next, Next::Nothing) {
            Next::Nothing => return None,
            Next::Serve => Command::Role(AccessPointAsk::Start(self.side.start.take()?)),
            Next::Halt => Command::Role(AccessPointAsk::Stop(self.side.halt.take()?)),
            Next::Stop => Command::ShutDown(self.side.stop.take()?),
        })
    }

    fn refused(&mut self, AccessPointRefused { ask, why }: AccessPointRefused<'id>) {
        match ask {
            AccessPointAsk::Start(permission) => {
                self.side.start = Permit::Here(permission);
                give(&mut self.answers.serve, Err(why));
            }
            // It is refused as all goes down, which ends the network too.
            AccessPointAsk::Stop(permission) => {
                self.side.halt = Permit::Here(permission);
                give(&mut self.answers.halt, ());
            }
        }
    }

    fn told(&mut self, told: AccessPointTold<'id, CLIENTS>) {
        match told {
            AccessPointTold::Started(permission, end) => {
                self.side.start = Permit::Here(permission);
                match end {
                    Started::Serves(on) => self.book.stands(NetworkStands::Serves(on)),
                    Started::GivenUp(why) => self.book.stands(NetworkStands::GivenUp(why)),
                    Started::Replaced => {}
                }
                give(&mut self.answers.serve, Ok(end));
            }
            AccessPointTold::Stopped(permission) => {
                self.side.halt = Permit::Here(permission);
                self.book.stands(NetworkStands::None);
                give(&mut self.answers.halt, ());
            }
            AccessPointTold::Serves(on) => self.book.stands(NetworkStands::Serves(on)),
            AccessPointTold::Interrupted { why, again } => {
                self.book.stands(NetworkStands::Interrupted { why, again });
            }
            AccessPointTold::Down { why } => self.book.stands(NetworkStands::GivenUp(why)),
            // There is no station for which it would.
            AccessPointTold::GivesWay => {}
            AccessPointTold::Joined {
                client,
                address,
                security,
            } => {
                let since = self.now;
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

    fn compute(&mut self, (operation, end): (Operation<'_, ResponderAsker>, Curve<'p>)) {
        // Whoever has the end has no question in work.
        *self.curve = InWork::Out(end.ask(Question::of(operation)));
    }

    fn completion(&mut self) -> Option<(Completion<ResponderAsker>, Curve<'p>)> {
        let (came, end) = self.curve.answer(self.cx)?;
        let completion = came.unwrap_or_else(|LetGo(question)| question.stopped());
        Some((completion, end))
    }

    fn take_down(&mut self, end: Down<'p, X>) {
        *self.under = InWork::Out(end.ask(self.down));
    }

    fn is_down(&mut self) -> Option<Down<'p, X>> {
        self.under.answer(self.cx).map(|(_, end)| end)
    }

    fn retired(
        &mut self,
        retired: Retired<'id, RadiosTicket<X>, Permits<'p, X, CLIENTS>, Down<'p, X>>,
    ) {
        *self.life = Life::Retired(retired);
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
    'p,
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
    program: Program<'_, 'p, '_, X, PEERS, CLIENTS, UNITS>,
    grounds: Grounds<'_, ARBITER, MACHINE, CONTROLLER>,
    (config, policies): (impl Fn() -> ApConfig<X::Caps>, &Policies<X::Caps>),
    lent: Lent<'_, E, G, W>,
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
        mut rest,
        secrets: (secrets, token_curve),
        making,
        book,
        rounds,
        down,
    } = program;
    // Apart from the call, which keeps nothing of its own: what is named here lies in the future once.
    async move {
        // What of either is in work goes on over a turn, and none over an installation: it retires with both ends.
        let (mut curve, mut under) = (InWork::Nothing, InWork::Nothing);
        let book = book.write(Book::nobody());
        // The secrets are made beside all of it, also where there is no installation.
        let secrets = making.write(Making::new(secrets, token_curve, rounds));
        loop {
            rest = {
                let (ends, answers, book) = (&mut *ends, &mut *answers, &mut *book);
                let (curve, under, secrets) = (&mut curve, &mut under, &mut *secrets);
                let (config, policies) = (&config, policies);
                let (engines, random) = (&mut *lent.engines, &mut *lent.random);
                let drops = &mut *lent.drops;
                let arbiter: &mut Ground<ARBITER> = &mut *grounds.arbiter;
                let machine: &mut Ground<MACHINE> = &mut *grounds.machine;
                let controller: &mut Ground<CONTROLLER> = &mut *grounds.controller;
                pinned!(
                    installed = branded::<Pools, _>(async move |mint, _grant| {
                        let (authority, ()) = mint.into_pools();
                        let place: &mut MaybeUninit<ArbiterOf<'_, X>> = arbiter.lay();
                        // It has no stay on another channel: the places of a station's are left.
                        let (arbiter, _) = Arbiter::place(place, policies.arbiter, authority);
                        let AtRest {
                            radio,
                            access_point,
                            under_the_port,
                        } = rest;
                        let place: &mut MaybeUninit<MachineOf<'_, 'p, X, CLIENTS, EXCHANGES>> =
                            machine.lay();
                        let parts = AccessPointParts {
                            machine: AccessPoint::build(place, config(), access_point),
                            policy: AccessPointPolicy {
                                retry: policies.retry,
                                on: policies.on,
                            },
                        };
                        let (mut controller, permissions) =
                            ControllerOf::<'_, '_, '_, 'p, X, CLIENTS, EXCHANGES>::place(
                                controller.lay(),
                                arbiter,
                                parts,
                                radio,
                                (policies.radio, under_the_port),
                            );
                        let Permissions { roles, shutdown } = permissions;
                        let mut side = Side {
                            start: Permit::Here(roles.start),
                            halt: Permit::Here(roles.stop),
                            stop: Permit::Here(shutdown),
                        };
                        loop {
                            let mut life = Life::Serves;
                            let turned = poll_fn(|cx| {
                                // Before anything is looked into: what comes from here on wakes this task.
                                told.register(cx);
                                let next = asked(answers, &side, cx);
                                if side.stop.is_here()
                                    && answers.network.poll_arrived(cx).is_ready()
                                    && let Some(reply) = answers.network.try_next()
                                {
                                    reply.answer(|profile| {
                                        let named = controller.set_profile(&profile);
                                        (named.map_err(|_| profile), ())
                                    });
                                }
                                let mut lanes = AccessPointLanes {
                                    radio: &mut ends.radio,
                                    access_point: &mut ends.access_point,
                                    units: &mut ends.units,
                                };
                                let now = timer.now();
                                let mut above = Around {
                                    answers,
                                    side: &mut side,
                                    book,
                                    next,
                                    curve,
                                    under,
                                    down,
                                    drops,
                                    life: &mut life,
                                    now,
                                    cx,
                                };
                                let mut beside = Beside {
                                    engines,
                                    random,
                                    // Its machine has nothing else to say.
                                    events: &mut (),
                                    now,
                                };
                                Poll::Ready(turn(
                                    &mut controller,
                                    &mut lanes,
                                    &mut above,
                                    &mut beside,
                                ))
                            })
                            .await;
                            if turned.radio.is_raised() {
                                level.notify();
                            }
                            if let Life::Retired(retired) = life {
                                let rest = AtRest {
                                    radio: retired.radio,
                                    access_point: retired.roles,
                                    under_the_port: retired.down,
                                };
                                return (((), ()), rest);
                            }
                            tells(answers, book).await;
                            let made = poll_fn(|cx| Poll::Ready(secrets.turn(engines, cx))).await;
                            match (turned.again, made) {
                                // Others of this level have their turn first.
                                (Signal::Raised, _) | (_, Signal::Raised) => give_way().await,
                                (Signal::Quiet, Signal::Quiet) => {
                                    woken_or(async {
                                        match turned.until {
                                            Some(at) => timer.wait_until(at).await,
                                            None => pending().await,
                                        }
                                    })
                                    .await;
                                }
                            }
                        }
                    })
                );
                installed.await
            };
            // An owner that is gone took all of it down as it went.
            let asked = rest.under_the_port.ask(down);
            let (_, end) = secrets.beside(&mut *lent.engines, asked.answered()).await;
            rest.under_the_port = end;
            book.stands(NetworkStands::None);
            give(&mut answers.stop, ());
        }
    }
}

/// How many exchanges of SAE an access point has places for at once.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExchangesAtOnce<const EXCHANGES: usize>;

/// What the application asks next: its Stop first, and behind that nothing of this controller. Each end
/// whose question is not in work has this task as the one that its next question wakes.
fn asked<const CLIENTS: usize>(
    answers: &mut Answers<'_, '_, CLIENTS>,
    side: &Side<'_>,
    cx: &mut Context<'_>,
) -> Next {
    if !side.stop.is_here() {
        return Next::Nothing;
    }
    let mut next = Next::Nothing;
    if side.start.is_here() && answers.serve.poll_arrived(cx).is_ready() {
        next = Next::Serve;
    }
    if side.halt.is_here() && answers.halt.poll_arrived(cx).is_ready() {
        next = Next::Halt;
    }
    if answers.stop.poll_arrived(cx).is_ready() {
        next = Next::Stop;
    }
    next
}

/// Tell the application where the network stands and who its clients are, each if it asks and was not told.
async fn tells<const CLIENTS: usize>(
    answers: &mut Answers<'_, '_, CLIENTS>,
    book: &mut Book<CLIENTS>,
) {
    poll_fn(|cx| {
        // The next question of either wakes this task.
        if answers.standing.poll_arrived(cx).is_ready() && book.say_network == Say::Owed {
            give(&mut answers.standing, book.network);
            book.say_network = Say::Told;
        }
        if answers.clients.poll_arrived(cx).is_ready()
            && book.say_clients == Say::Owed
            && let Some(reply) = answers.clients.try_next()
        {
            reply.answer(|place| {
                book.clients.write_to(place);
                (place, ())
            });
            book.say_clients = Say::Told;
        }
        Poll::Ready(())
    })
    .await;
}
