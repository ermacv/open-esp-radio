//! The task that has the radio's controller, on the application's level, and what an application asks it
//! by.
//!
//! **An application has five ends** ([`Asks`]), one a kind of question, each spent while its question is in
//! work: so it asks one thing of a kind at a time by the types, and a Disconnect while its Connect is out.
//! It sees no lane, no ticket and no proof.
//!
//! A stop ends the installation and all that is under the port, and the next one is there at once, its
//! radio off: the network is named anew, and a Connect makes the whole start.

use core::convert::Infallible;
use core::future::{pending, poll_fn};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::{Context, Poll};

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::exchange::{Answering, Asked, Asking, Exchange, LetGo};
use oer_portable_memory_hand_over::{QueueNotify, WakingSpscReceiver};
use oer_portable_memory_placement::{Ground, pinned};
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{
    ArbiterPool, FrameRoom, InstanceChannel, Signal, SignalMetadata,
};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, CheckedArbiterPolicy};
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_controller::permission::{Permission, kind};
use oer_protocols_ieee80211_core_controller::station::{
    Connected, Link, StationAlone, StationAsk, StationFailure, StationParts, StationPolicy,
    StationRefusal, StationRefused, StationTold,
};
use oer_protocols_ieee80211_core_controller::{
    Command, Controller, Permissions, PortChannel, Retired,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    EmptyGroupRoom, EmptyKeyRoom, EmptyLinkRoom, StationTickets,
};
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_sta::events::StaEvent;
use oer_protocols_ieee80211_core_roles_sta::machine::{
    BeaconsStand, GroupCapacity, StaConfig, StaProfile, StaProfileRefused, StaRxError, StaTypes,
    Station, StationLeft, StationPermits, StationResources, StationRoom,
};
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_radio_contracts_installation::{Child, LocalId, Root, branded};

use crate::controller::{Above, Beside, StationLanes, turn};
use crate::heard::ControllerUnits;
use crate::radio::{self, RadioTicket};
use crate::secret::{self, Making};
use crate::station::{self, StationTicket};
use crate::turns::give_way;

/// Whether a station took its network's name and secret; else they come back.
pub type Named<K> = Result<(), StaProfileRefused<K>>;
/// What a Connect came to, or why the station did not take it.
pub type ConnectEnd = Result<Connected, StationRefusal>;

/// Where a station stands, as its application is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Standing {
    pub link: LinkStands,
    /// Whether the network said that each of its access points has WPA3: who keeps the profile keeps
    /// WPA3 alone from then on.
    pub transition: Transition,
    /// How the station reads the beacons of its link: open without one.
    pub beacons: BeaconsStand,
}

/// Whether the network goes on having access points without WPA3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Transition {
    /// Nothing was said of it.
    Unsaid,
    /// Each of its access points has WPA3.
    Over,
}

/// Its link.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkStands {
    /// There is none, and none was lost since it was asked for.
    None,
    Linked(Link),
    /// It is over, and the policy makes another from then on.
    Interrupted {
        why: StationFailure,
        again: Instant,
    },
    /// The policy has no attempt left.
    GivenUp(StationFailure),
}

/// The places of an application's questions, each with that of its answers.
pub struct Desk<K> {
    network: Exchange<StaProfile<K>, Named<K>>,
    connect: Exchange<(), ConnectEnd>,
    disconnect: Exchange<(), ()>,
    stop: Exchange<(), ()>,
    standing: Exchange<(), Standing>,
}

/// The application's ends.
pub struct Asks<'d, K> {
    /// Name the network of the next Connect. A linked station takes none.
    pub network: Asking<'d, StaProfile<K>, Named<K>>,
    /// Link the station to it. It is answered as a link stands, or as the policy has no attempt left.
    pub connect: Asking<'d, (), ConnectEnd>,
    /// End its link, and its Connect.
    pub disconnect: Asking<'d, (), ()>,
    /// End the installation, and take down all that is under the port. The network it was named is forgotten
    /// with it: the next installation is as the first, and is named one before a Connect.
    pub stop: Asking<'d, (), ()>,
    /// Where the station stands, once that is not what was answered last: the last state alone, of those
    /// that came between.
    pub standing: Asking<'d, (), Standing>,
}

/// The ends of the task that answers it.
pub struct Answers<'d, K> {
    network: Answering<'d, StaProfile<K>, Named<K>>,
    connect: Answering<'d, (), ConnectEnd>,
    disconnect: Answering<'d, (), ()>,
    stop: Answering<'d, (), ()>,
    standing: Answering<'d, (), Standing>,
}

impl<K> Desk<K> {
    /// The places, empty.
    pub const fn new() -> Self {
        Self {
            network: Exchange::new(),
            connect: Exchange::new(),
            disconnect: Exchange::new(),
            stop: Exchange::new(),
            standing: Exchange::new(),
        }
    }

    /// The application's ends and its answerer's.
    pub fn split(&mut self) -> (Asks<'_, K>, Answers<'_, K>) {
        let (ask_network, network) = self.network.split();
        let (ask_connect, connect) = self.connect.split();
        let (ask_disconnect, disconnect) = self.disconnect.split();
        let (ask_stop, stop) = self.stop.split();
        let (ask_standing, standing) = self.standing.split();
        (
            Asks {
                network: ask_network,
                connect: ask_connect,
                disconnect: ask_disconnect,
                stop: ask_stop,
                standing: ask_standing,
            },
            Answers {
                network,
                connect,
                disconnect,
                stop,
                standing,
            },
        )
    }
}

impl<K> Default for Desk<K> {
    fn default() -> Self {
        Self::new()
    }
}

/// The pools of the controller's installation: the arbiter's, and the station's configuration.
type Pools = (ArbiterPool, ());
type Installation<'id> = Root<LocalId<'id>>;

/// What a composition is over: the types that its controller's side names.
pub trait Composed: 'static {
    /// The channel that the port is tuned to.
    type Channel: InstanceChannel;
    /// A block of the port's transmit side.
    type Block: FrameRoom;
    /// A received frame, lent.
    type Unit: AsRef<[u8]>;
    /// The evidence of one.
    type Meta: SignalMetadata;
    /// What the owner of all that is under the port is asked, to take it down.
    type Down: Copy;
    /// The brands of the radio's lane, of the station's and of the units'.
    type OfRadio;
    type OfStation;
    type OfUnits;
}

/// The capabilities of its port.
type Caps<X> = <<X as Composed>::Channel as InstanceChannel>::Caps;

/// The right to ask the curve's engine: the asking end itself, which an operation spends and its answer gives
/// back.
pub type Curve<'p> = Asking<'p, Question<StationAsker>, Completion<StationAsker>>;
/// The right to have all under the port taken down, the same.
pub type Down<'p, X> = Asking<'p, <X as Composed>::Down, ()>;

/// The station's types, of the installation `'id` of a program whose places live for `'p`.
pub struct Types<'id, 'p, X>(PhantomData<fn(&'id X) -> &'id X>, PhantomData<&'p ()>);

impl<'id, 'p, X: Composed> StaTypes for Types<'id, 'p, X> {
    type ArbiterPath = Child<Installation<'id>, 0>;
    type ConfigurationPath = Child<Installation<'id>, 1>;
    type Ticket = StationTicket<X::OfStation>;
    type Block = X::Block;
    type RxMeta = X::Meta;
    type Curve = Curve<'p>;
}

type Alone<'r, 'id, 'p, X> = StationAlone<'r, 'id, Types<'id, 'p, X>, <X as Composed>::Channel>;
type Ticket<X> = RadioTicket<<X as Composed>::OfRadio>;
type Left<'id, 'p, X> = StationLeft<Types<'id, 'p, X>, Caps<X>>;
/// What lies in the place of the arbiter.
pub type ArbiterOf<'id, X> = Arbiter<'id, <X as Composed>::Channel, Child<Installation<'id>, 0>>;
/// What lies in the place of the station's machine.
pub type MachineOf<'r, 'id, 'p, X> =
    StationRoom<'r, 'id, Types<'id, 'p, X>, <X as Composed>::Channel>;
/// What lies in the place of the controller.
pub type ControllerOf<'a, 'r, 'id, 'p, X> =
    Controller<'a, 'id, Alone<'r, 'id, 'p, X>, Ticket<X>, Down<'p, X>>;

/// The grounds of one installation's machines, each as large as what lies in it: [`ArbiterOf`],
/// [`MachineOf`] and [`ControllerOf`].
pub struct Grounds<'g, const ARBITER: usize, const MACHINE: usize, const CONTROLLER: usize> {
    pub arbiter: &'g mut Ground<ARBITER>,
    pub machine: &'g mut Ground<MACHINE>,
    pub controller: &'g mut Ground<CONTROLLER>,
}

/// What a controller is made with and leaves whole: the tickets of its lanes, the rooms in which its words
/// cross, and its rights to ask the owner of the curve's engine and the one of what is under the port. All
/// three stand on one level.
pub struct AtRest<'p, X: Composed> {
    pub radio: RadioTickets<RadioTicket<X::OfRadio>>,
    pub station: StationTickets<StationTicket<X::OfStation>>,
    pub link: EmptyLinkRoom<Caps<X>>,
    pub pairwise: EmptyKeyRoom,
    pub group: EmptyGroupRoom,
    pub curve: Curve<'p>,
    pub under_the_port: Down<'p, X>,
}

/// The controller's ends of its three lanes.
pub struct Ends<'p, X: Composed, const UNITS: usize> {
    pub radio: radio::ControllerEnd<'p, X::OfRadio, PortChannel<X::Channel>>,
    pub station: station::ControllerEnd<'p, X::OfStation, X::Block, Caps<X>>,
    pub units: ControllerUnits<'p, X::OfUnits, X::Unit, X::Meta, 1, UNITS>,
}

/// The application's numbers.
pub struct Policies<C: InstanceChannel> {
    /// How the station's visits of other channels are laid out, checked for a station alone.
    pub arbiter: CheckedArbiterPolicy<C>,
    pub station: StationPolicy,
    /// How often and when a radio that fails is started again.
    pub radio: &'static RadioPolicy,
}

/// A question of one kind that is in work, and nothing between two: whoever asks the next has the end, which
/// the answer brought back.
enum InWork<'e, Q, A> {
    Nothing,
    Out(Asked<'e, Q, A>),
}

/// An answer, or the question that nobody answers, and the end to ask by.
type Answered<'e, Q, A> = (Result<A, LetGo<Q>>, Asking<'e, Q, A>);

impl<'e, Q, A> InWork<'e, Q, A> {
    /// What came of the question, if one is in work; else `cx` is woken by it.
    fn answer(&mut self, cx: &mut Context<'_>) -> Option<Answered<'e, Q, A>> {
        match core::mem::replace(self, Self::Nothing) {
            Self::Nothing => None,
            Self::Out(asked) => match asked.poll(cx) {
                Ok(answered) => Some(answered),
                Err(asked) => {
                    *self = Self::Out(asked);
                    None
                }
            },
        }
    }
}

/// The application's permission of one kind.
enum Permit<'id, Kind> {
    Here(Permission<'id, Kind>),
    /// Its command is in work.
    Out,
}

impl<'id, Kind> Permit<'id, Kind> {
    const fn is_here(&self) -> bool {
        matches!(self, Self::Here(_))
    }

    fn take(&mut self) -> Option<Permission<'id, Kind>> {
        match core::mem::replace(self, Self::Out) {
            Self::Here(permission) => Some(permission),
            Self::Out => None,
        }
    }
}

/// Whether the application was told where the station stands.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Say {
    Told,
    Owed,
}

/// What the application has of one controller.
struct Side<'id> {
    connect: Permit<'id, kind::Connect>,
    disconnect: Permit<'id, kind::Disconnect>,
    stop: Permit<'id, kind::Shutdown>,
}

/// What it is told of where the station stands, over all of them.
struct Book {
    standing: Standing,
    say: Say,
}

impl Book {
    const fn new() -> Self {
        Self {
            standing: Standing {
                link: LinkStands::None,
                transition: Transition::Unsaid,
                beacons: BeaconsStand::Open,
            },
            say: Say::Owed,
        }
    }

    fn link(&mut self, link: LinkStands) {
        self.stands(Standing {
            link,
            beacons: BeaconsStand::Open,
            ..self.standing
        });
    }

    fn beacons(&mut self, beacons: BeaconsStand) {
        self.stands(Standing {
            beacons,
            ..self.standing
        });
    }

    fn transition(&mut self, transition: Transition) {
        self.stands(Standing {
            transition,
            ..self.standing
        });
    }

    fn stands(&mut self, standing: Standing) {
        if standing != self.standing {
            *self = Self {
                standing,
                say: Say::Owed,
            };
        }
    }
}

/// What the application asks next.
#[derive(Clone, Copy)]
enum Next {
    Nothing,
    Connect,
    Disconnect,
    Stop,
}

/// Whether the controller goes on.
enum Life<'id, T, P, D> {
    Serves,
    Retired(Retired<'id, T, P, D>),
}

/// The application's level around the controller, for one turn.
struct Around<'t, 'c, 'd, 'p, 'id, X: Composed, W> {
    answers: &'t mut Answers<'d, Caps<X>>,
    side: &'t mut Side<'id>,
    book: &'t mut Book,
    next: Next,
    curve: &'t mut InWork<'p, Question<StationAsker>, Completion<StationAsker>>,
    under: &'t mut InWork<'p, X::Down, ()>,
    down: X::Down,
    drops: &'t mut W,
    life: &'t mut Life<'id, Ticket<X>, Left<'id, 'p, X>, Down<'p, X>>,
    cx: &'t mut Context<'c>,
}

impl<'r, 'id, 'p, X, W, S> Above<'id, Alone<'r, 'id, 'p, X>, Ticket<X>, S>
    for Around<'_, '_, '_, 'p, 'id, X, W>
where
    X: Composed,
    W: EventSink<StaRxError<S>>,
    S: Copy,
{
    type Down = Down<'p, X>;

    fn command(&mut self) -> Option<Command<'id, StationAsk<'id>>> {
        Some(match core::mem::replace(&mut self.next, Next::Nothing) {
            Next::Nothing => return None,
            Next::Connect => Command::Role(StationAsk::Connect(self.side.connect.take()?)),
            Next::Disconnect => Command::Role(StationAsk::Disconnect(self.side.disconnect.take()?)),
            Next::Stop => Command::ShutDown(self.side.stop.take()?),
        })
    }

    fn refused(&mut self, StationRefused { ask, why }: StationRefused<'id>) {
        match ask {
            StationAsk::Connect(permission) => {
                self.side.connect = Permit::Here(permission);
                give(&mut self.answers.connect, Err(why));
            }
            // It is refused as the station goes down, which ends its link too.
            StationAsk::Disconnect(permission) => {
                self.side.disconnect = Permit::Here(permission);
                give(&mut self.answers.disconnect, ());
            }
            // Nobody asks for one.
            StationAsk::Scan(_) => {}
        }
    }

    fn told(&mut self, told: StationTold<'id>) {
        match told {
            StationTold::Connected(permission, end) => {
                self.side.connect = Permit::Here(permission);
                match end {
                    Connected::Linked(link) => self.book.link(LinkStands::Linked(link)),
                    Connected::GivenUp(why) => self.book.link(LinkStands::GivenUp(why)),
                    Connected::Replaced => {}
                }
                give(&mut self.answers.connect, Ok(end));
            }
            StationTold::Disconnected(permission) => {
                self.side.disconnect = Permit::Here(permission);
                self.book.link(LinkStands::None);
                give(&mut self.answers.disconnect, ());
            }
            StationTold::Linked(link) => self.book.link(LinkStands::Linked(link)),
            StationTold::Interrupted { why, again } => {
                self.book.link(LinkStands::Interrupted { why, again });
            }
            StationTold::Down { why } => self.book.link(LinkStands::GivenUp(why)),
            StationTold::TransitionOver => self.book.transition(Transition::Over),
            StationTold::Beacons(beacons) => self.book.beacons(beacons),
            // Nobody asks for one.
            StationTold::Scanned(..) => {}
        }
    }

    fn dropped(&mut self, why: StaRxError<S>) {
        self.drops.event(why);
    }

    fn compute(&mut self, (operation, end): (Operation<'_, StationAsker>, Curve<'p>)) {
        // Whoever has the end has no question in work.
        *self.curve = InWork::Out(end.ask(Question::of(operation)));
    }

    fn completion(&mut self) -> Option<(Completion<StationAsker>, Curve<'p>)> {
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

    fn retired(&mut self, retired: Retired<'id, Ticket<X>, Left<'id, 'p, X>, Down<'p, X>>) {
        *self.life = Life::Retired(retired);
    }
}

/// Answer the question that lies there: it stayed in its place while its command was in work.
fn give<Q, A>(end: &mut Answering<'_, Q, A>, answer: A) {
    if let Some(reply) = end.try_next() {
        reply.give(answer);
    }
}

/// What the task has for the program's life beside its machines' grounds.
pub struct Program<'p, X: Composed, const UNITS: usize> {
    pub ends: Ends<'p, X, UNITS>,
    pub rest: AtRest<'p, X>,
    /// The first block of each installation, from the radio's level.
    pub blocks: WakingSpscReceiver<'p, X::Block, 1>,
    pub answers: Answers<'p, Caps<X>>,
    /// The questions for a network's secret ([`secret`]), and the right to ask the curve's engine for it.
    pub secrets: (secret::Answers<'p>, secret::Curve<'p>),
    /// Where the secret that is made lies meanwhile.
    pub making: &'p mut MaybeUninit<Making<'p>>,
    /// How many rounds of a pre-shared key a turn of the task takes: what its engine takes for them holds off the
    /// others of its level.
    pub rounds: RoundsATurn,
    /// What the owner of all under the port is asked, to take it down.
    pub down: X::Down,
}

/// What each turn is lent for the program's life.
pub struct Lent<'t, E, G, V, W> {
    pub engines: &'t mut E,
    pub random: &'t mut G,
    /// What the station's machine reports.
    pub events: &'t mut V,
    /// Why it dropped a frame.
    pub drops: &'t mut W,
}

/// Serve the application for good: one installation behind the other, each until the application stops it.
///
/// `config` is what each station is built of. This task is told by `told` of what goes up its lanes, and
/// tells the radio's level by `level`.
pub fn serve<
    'p,
    X,
    E,
    G,
    V,
    W,
    const UNITS: usize,
    const GROUPS: usize,
    const ARBITER: usize,
    const MACHINE: usize,
    const CONTROLLER: usize,
>(
    program: Program<'p, X, UNITS>,
    grounds: Grounds<'_, ARBITER, MACHINE, CONTROLLER>,
    (config, policies): (impl Fn() -> StaConfig<X::Channel>, &Policies<X::Channel>),
    lent: Lent<'_, E, G, V, W>,
    (told, level): (&impl QueueNotify, &impl QueueNotify),
    timer: &impl Timer,
    _capacity: GroupCapacity<GROUPS>,
) -> impl Future<Output = Infallible>
where
    X: Composed,
    E: Engines,
    G: RandomSource,
    V: EventSink<StaEvent>,
    W: EventSink<StaRxError<E::Stop>>,
{
    let Program {
        mut ends,
        mut rest,
        mut blocks,
        mut answers,
        secrets: (secrets, token_curve),
        making,
        rounds,
        down,
    } = program;
    // Apart from the call, which keeps nothing of its own: what is named here lies in the future once.
    async move {
        // What of either is in work goes on over a turn, and none over an installation: it retires with both ends.
        let (mut curve, mut under) = (InWork::Nothing, InWork::Nothing);
        let mut book = Book::new();
        // The secrets are made beside all of it, also where there is no installation.
        let secrets = making.write(Making::new(secrets, token_curve, rounds));
        loop {
            let block = secrets
                .beside(&mut *lent.engines, async {
                    loop {
                        if let Some(block) = blocks.try_receive() {
                            break block;
                        }
                        blocks.ready().await;
                    }
                })
                .await;
            rest = {
                let (ends, answers, book) = (&mut ends, &mut answers, &mut book);
                let (curve, under, secrets) = (&mut curve, &mut under, &mut *secrets);
                let (config, policies) = (&config, policies);
                let (engines, random, events) =
                    (&mut *lent.engines, &mut *lent.random, &mut *lent.events);
                let drops = &mut *lent.drops;
                let arbiter: &mut Ground<ARBITER> = &mut *grounds.arbiter;
                let machine: &mut Ground<MACHINE> = &mut *grounds.machine;
                let controller: &mut Ground<CONTROLLER> = &mut *grounds.controller;
                pinned!(
                    installed = branded::<Pools, _>(async move |mint, _grant| {
                        let (authority, ()) = mint.into_pools();
                        let place: &mut MaybeUninit<ArbiterOf<'_, X>> = arbiter.lay();
                        let (arbiter, places) = Arbiter::place(place, policies.arbiter, authority);
                        let AtRest {
                            radio,
                            station,
                            link,
                            pairwise,
                            group,
                            curve: ask_curve,
                            under_the_port,
                        } = rest;
                        let permits = StationPermits {
                            tickets: station,
                            block,
                            link,
                            pairwise,
                            group,
                            curve: ask_curve,
                        };
                        let (machine, credits) =
                            Station::<'_, '_, Types<'_, 'p, X>, X::Channel>::build(
                                machine.lay(),
                                config(),
                                StationResources { places, permits },
                                GroupCapacity::<GROUPS>::new(),
                            );
                        let parts = StationParts {
                            machine,
                            credits,
                            policy: policies.station,
                        };
                        let (mut controller, permissions) =
                            ControllerOf::<'_, '_, '_, 'p, X>::place(
                                controller.lay(),
                                arbiter,
                                parts,
                                radio,
                                (policies.radio, under_the_port),
                            );
                        let Permissions { roles, shutdown } = permissions;
                        let mut side = Side {
                            connect: Permit::Here(roles.connect),
                            disconnect: Permit::Here(roles.disconnect),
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
                                    let (_, named) = reply.answer(|profile| {
                                        let named = controller.set_profile(profile);
                                        let taken = named.is_ok();
                                        (named, taken)
                                    });
                                    if named {
                                        book.transition(Transition::Unsaid);
                                    }
                                }
                                let mut lanes = StationLanes {
                                    radio: &mut ends.radio,
                                    station: &mut ends.station,
                                    units: &mut ends.units,
                                };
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
                                    cx,
                                };
                                let mut beside = Beside {
                                    engines,
                                    random,
                                    events,
                                    now: timer.now(),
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
                                let StationLeft {
                                    tickets,
                                    link,
                                    pairwise,
                                    group,
                                    curve,
                                } = retired.roles;
                                let rest = AtRest {
                                    radio: retired.radio,
                                    station: tickets,
                                    link,
                                    pairwise,
                                    group,
                                    curve,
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
            book.stands(Book::new().standing);
            give(&mut answers.stop, ());
        }
    }
}

/// What the application asks next: its Stop first, and behind that nothing of this controller. Each end
/// whose question is not in work has this task as the one that its next question wakes.
fn asked<K>(answers: &mut Answers<'_, K>, side: &Side<'_>, cx: &mut Context<'_>) -> Next {
    if !side.stop.is_here() {
        return Next::Nothing;
    }
    let mut next = Next::Nothing;
    if side.connect.is_here() && answers.connect.poll_arrived(cx).is_ready() {
        next = Next::Connect;
    }
    if side.disconnect.is_here() && answers.disconnect.poll_arrived(cx).is_ready() {
        next = Next::Disconnect;
    }
    if answers.stop.poll_arrived(cx).is_ready() {
        next = Next::Stop;
    }
    next
}

/// Tell the application where the station stands, if it asks and was not told.
async fn tells<K>(answers: &mut Answers<'_, K>, book: &mut Book) {
    poll_fn(|cx| {
        // The next question wakes this task.
        if answers.standing.poll_arrived(cx).is_ready() && book.say == Say::Owed {
            give(&mut answers.standing, book.standing);
            book.say = Say::Told;
        }
        Poll::Ready(())
    })
    .await;
}

/// Wait until this task is polled again, or until `time`. Whoever has something for it was given its waker
/// before.
async fn woken_or(time: impl Future<Output = ()>) {
    pinned!(mut time = time);
    let mut asleep = false;
    // The first `Ready` ends the wait: `time` is not polled after its end.
    poll_fn(|cx| {
        if asleep || time.as_mut().poll(cx).is_ready() {
            return Poll::Ready(());
        }
        asleep = true;
        Poll::Pending
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_core_roles_sta::machine::{BeaconRefusals, StaDisconnectReason};

    /// How the beacons are read is of the link that stands: another word of the link begins it anew. Each change is
    /// owed to the application, and a repetition is none.
    #[test]
    fn the_word_of_the_beacons_ends_with_its_link() {
        let mut book = Book::new();
        let refused = BeaconsStand::Refused(BeaconRefusals::NONE);
        book.beacons(refused);
        assert_eq!(book.standing.beacons, refused);
        book.say = Say::Told;
        book.beacons(refused);
        assert!(book.say == Say::Told);
        book.transition(Transition::Over);
        assert_eq!(book.standing.beacons, refused);
        book.link(LinkStands::GivenUp(StationFailure::Station(
            StaDisconnectReason::Lost,
        )));
        assert_eq!(book.standing.beacons, BeaconsStand::Open);
        assert!(book.say == Say::Owed);
    }
}
