//! The task that has the radio's controller, on the application's level, and what an application asks it
//! by.
//!
//! **An application has a handle and a watch** ([`Station`](crate::handles::Station), [`StationWatch`]), and sees no lane, no
//! ticket and no proof. What carries its commands here is a [`Desk`], an exchange a kind of question.
//!
//! The [radio's stop](program::RadioStop) ends the installation and all that is under the port, and the next one is there at once, its
//! radio off: a Connect makes the whole start.

use core::convert::Infallible;
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::num::NonZeroU32;
use core::task::Context;

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation, Question};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange, LetGo};
use oer_portable_memory_placement::Ground;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{FrameRoom, InstanceChannel, SignalMetadata};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, CheckedArbiterPolicy, StationPlaces};
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_controller::permission::kind;
use oer_protocols_ieee80211_core_controller::station::{
    Connected, Link, StationAlone, StationAsk, StationAsked, StationFailure, StationParts,
    StationPermissions, StationPolicy, StationRefusal, StationRefused, StationTold,
};
use oer_protocols_ieee80211_core_controller::{Controller, PortChannel};
use oer_protocols_ieee80211_core_datapath::engine::{
    EmptyGroupRoom, EmptyKeyRoom, EmptyLinkRoom, StationTickets,
};
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_ieee80211_core_roles_sta::events::StaEvent;
use oer_protocols_ieee80211_core_roles_sta::machine::{
    AirStands, BeaconsStand, GroupCapacity, StaConfig, StaProfile, StaRxError, StaTypes, Station,
    StationPermits, StationResources, StationRoom,
};
use oer_protocols_ieee80211_core_security_rsn::RoundsATurn;
use oer_protocols_ieee80211_core_security_rsn::sae::station::StationAsker;
use oer_protocols_radio_contracts_installation::Child;

use crate::asks::{InWork, Permit, give};
use crate::controller::StationLanes;
use crate::handles::{self, StationWatch};
use crate::heard::ControllerUnits;
use crate::program::{self, Installation, Installed, Path, RadioStopAnswers, Whole};
use crate::radio::{self, RadioTicket};
use crate::secret::{self, Making};
use crate::station::{self, StationTicket};

/// What a Connect came to, or why the station did not take it.
pub type ConnectEnd = Result<Connected, StationRefusal>;

/// Where a station stands, as its application is told.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Standing {
    pub link: LinkStands,
    /// Whether the network of the last Connect said that each of its access points has WPA3: who keeps the network
    /// keeps WPA3 alone of it from then on.
    pub transition: Transition,
    /// How the station reads the beacons of its link: open without one.
    pub beacons: BeaconsStand,
    /// Whether the network of its link has its stations silent: then what the application gives waits, and
    /// the link stands. Open without one.
    pub air: AirStands,
    pub failures: Failures,
}

/// The attempts that failed and the links that were over, but for what the application asked for, since the
/// controller began. They are told while a Connect still tries, too.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failures {
    None,
    /// So many, and why the last.
    Some {
        count: NonZeroU32,
        last: StationFailure,
    },
}

impl Failures {
    /// These and one more, for `why`.
    const fn and(self, why: StationFailure) -> Self {
        let count = match self {
            Self::None => NonZeroU32::MIN,
            Self::Some { count, .. } => count.saturating_add(1),
        };
        Self::Some { count, last: why }
    }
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
    connect: Exchange<StaProfile<K>, ConnectEnd>,
    disconnect: Exchange<(), ()>,
    standing: Exchange<(), Standing>,
}

/// The ends of the task that answers it.
pub struct Answers<'d, K> {
    connect: Answering<'d, StaProfile<K>, ConnectEnd>,
    disconnect: Answering<'d, (), ()>,
    standing: Answering<'d, (), Standing>,
}

impl<K> Desk<K> {
    /// The places, empty.
    pub const fn new() -> Self {
        Self {
            connect: Exchange::new(),
            disconnect: Exchange::new(),
            standing: Exchange::new(),
        }
    }

    /// The application's handle with its watch, and the ends of the task that answers them.
    pub fn split(&mut self) -> (Handles<'_, K>, Answers<'_, K>) {
        let (ask_connect, connect) = self.connect.split();
        let (ask_disconnect, disconnect) = self.disconnect.split();
        let (ask_standing, standing) = self.standing.split();
        (
            Handles {
                station: handles::Station::new(ask_connect, ask_disconnect),
                watch: StationWatch::new(ask_standing),
            },
            Answers {
                connect,
                disconnect,
                standing,
            },
        )
    }
}

/// What an application has of a station.
pub struct Handles<'d, K> {
    pub station: handles::Station<'d, K>,
    pub watch: StationWatch<'d>,
}

impl<K> Default for Desk<K> {
    fn default() -> Self {
        Self::new()
    }
}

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
    type ArbiterPath = Path<'id>;
    type ConfigurationPath = Child<Installation<'id>, 1>;
    type Ticket = StationTicket<X::OfStation>;
    type Block = X::Block;
    type RxMeta = X::Meta;
    type Curve = Curve<'p>;
}

pub(crate) type Alone<'r, 'id, 'p, X> =
    StationAlone<'r, 'id, Types<'id, 'p, X>, <X as Composed>::Channel>;
type Ticket<X> = RadioTicket<<X as Composed>::OfRadio>;
pub(crate) type PermitsOf<'id, 'p, X> = StationPermits<Types<'id, 'p, X>, Caps<X>>;
/// What lies in the place of the arbiter.
pub type ArbiterOf<'id, X> = Arbiter<'id, <X as Composed>::Channel, Path<'id>>;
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

/// What a controller is made with and leaves whole: the tickets of its lanes, the block of the station's next
/// frame, the rooms in which its words cross, and its rights to ask the owner of the curve's engine and the one of what is under the port. All
/// three stand on one level.
pub struct AtRest<'p, X: Composed> {
    pub radio: RadioTickets<RadioTicket<X::OfRadio>>,
    pub station: StationTickets<StationTicket<X::OfStation>>,
    /// The program's one, whichever installation's port it is laid in.
    pub block: X::Block,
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

/// Whether the application was told where the station stands.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Say {
    Told,
    Owed,
}

/// What the application has of one station.
pub(crate) struct Permits<'id> {
    connect: Permit<'id, kind::Connect>,
    disconnect: Permit<'id, kind::Disconnect>,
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
                air: AirStands::Open,
                failures: Failures::None,
            },
            say: Say::Owed,
        }
    }

    fn link(&mut self, link: LinkStands) {
        self.stands(Standing {
            link,
            beacons: BeaconsStand::Open,
            air: AirStands::Open,
            ..self.standing
        });
    }

    /// An attempt or a link ended for `why`.
    fn failed(&mut self, why: StationFailure) {
        self.stands(Standing {
            failures: self.standing.failures.and(why),
            ..self.standing
        });
    }

    fn beacons(&mut self, beacons: BeaconsStand) {
        self.stands(Standing {
            beacons,
            ..self.standing
        });
    }

    fn air(&mut self, air: AirStands) {
        self.stands(Standing {
            air,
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

/// What the application asks next of the station.
#[derive(Clone, Copy)]
pub(crate) enum Next {
    Connect,
    Disconnect,
}

/// What the application asks of a station, and is told of it.
pub(crate) struct Application<'t, 'p, X: Composed, W> {
    answers: &'t mut Answers<'p, Caps<X>>,
    book: &'t mut Book,
    curve: &'t mut InWork<'p, Question<StationAsker>, Completion<StationAsker>>,
    drops: &'t mut W,
}

impl<'r, 'id, 'p, X, W, S> program::Application<'id, Alone<'r, 'id, 'p, X>, S>
    for Application<'_, 'p, X, W>
where
    X: Composed,
    W: EventSink<StaRxError<S>>,
    S: Copy,
{
    type Permits = Permits<'id>;
    type Next = Next;

    fn permits(permissions: StationPermissions<'id>) -> Permits<'id> {
        Permits {
            connect: Permit::Here(permissions.connect),
            disconnect: Permit::Here(permissions.disconnect),
        }
    }

    fn asked(&mut self, permits: &Permits<'id>, cx: &mut Context<'_>) -> Option<Next> {
        let mut next = None;
        if permits.connect.is_here() && self.answers.connect.poll_arrived(cx).is_ready() {
            next = Some(Next::Connect);
        }
        if permits.disconnect.is_here() && self.answers.disconnect.poll_arrived(cx).is_ready() {
            next = Some(Next::Disconnect);
        }
        next
    }

    fn command(
        &mut self,
        permits: &mut Permits<'id>,
        next: Next,
        takes: impl FnOnce(StationAsk<'_, 'id, Caps<X>>) -> Result<(), StationRefused<'id>>,
    ) -> Option<Result<(), StationRefused<'id>>> {
        match next {
            // It lies there until it is answered, and the controller has its copy of the network.
            Next::Connect => self.answers.connect.look(|network| {
                let permission = permits.connect.take()?;
                Some(takes(StationAsk::Connect(permission, network)))
            })?,
            Next::Disconnect => {
                let permission = permits.disconnect.take()?;
                Some(takes(StationAsk::Disconnect(permission)))
            }
        }
    }

    fn refused(
        &mut self,
        permits: &mut Permits<'id>,
        StationRefused { ask, why }: StationRefused<'id>,
    ) {
        match ask {
            StationAsked::Connect(permission) => {
                permits.connect = Permit::Here(permission);
                give(&mut self.answers.connect, Err(why));
            }
            // It is refused as the station goes down, which ends its link too.
            StationAsked::Disconnect(permission) => {
                permits.disconnect = Permit::Here(permission);
                give(&mut self.answers.disconnect, ());
            }
            // Nobody asks for one.
            StationAsked::Scan(_) => {}
        }
    }

    fn told(&mut self, permits: &mut Permits<'id>, told: StationTold<'id>, _now: Instant) {
        match told {
            StationTold::Connected(permission, end) => {
                permits.connect = Permit::Here(permission);
                match end {
                    Connected::Linked(link) => self.book.link(LinkStands::Linked(link)),
                    Connected::GivenUp(why) => {
                        self.book.failed(why);
                        self.book.link(LinkStands::GivenUp(why));
                    }
                    Connected::Replaced => {}
                }
                give(&mut self.answers.connect, Ok(end));
            }
            StationTold::Disconnected(permission) => {
                permits.disconnect = Permit::Here(permission);
                self.book.link(LinkStands::None);
                give(&mut self.answers.disconnect, ());
            }
            StationTold::Linked(link) => self.book.link(LinkStands::Linked(link)),
            StationTold::Failed { why, .. } => self.book.failed(why),
            StationTold::Interrupted { why, again } => {
                self.book.failed(why);
                self.book.link(LinkStands::Interrupted { why, again });
            }
            StationTold::Down { why } => {
                self.book.failed(why);
                self.book.link(LinkStands::GivenUp(why));
            }
            StationTold::TransitionOver => self.book.transition(Transition::Over),
            StationTold::TransitionUnsaid => self.book.transition(Transition::Unsaid),
            StationTold::Beacons(beacons) => self.book.beacons(beacons),
            StationTold::Air(air) => self.book.air(air),
            // Nobody asks for one.
            StationTold::Scanned(..) => {}
        }
    }

    fn dropped(&mut self, why: StaRxError<S>) {
        self.drops.event(why);
    }

    fn compute(
        &mut self,
        (operation, end): (Operation<'_, StationAsker>, Curve<'p>),
        cx: &mut Context<'_>,
    ) {
        self.curve.ask(end, Question::of(operation), cx);
    }

    fn completion(
        &mut self,
        cx: &mut Context<'_>,
    ) -> Option<(Completion<StationAsker>, Curve<'p>)> {
        let (came, end) = self.curve.answer(cx)?;
        let completion = came.unwrap_or_else(|LetGo(question)| question.stopped());
        Some((completion, end))
    }

    fn tells(&mut self, cx: &mut Context<'_>) {
        // The next question wakes this task.
        if self.answers.standing.poll_arrived(cx).is_ready() && self.book.say == Say::Owed {
            give(&mut self.answers.standing, self.book.standing);
            self.book.say = Say::Told;
        }
    }
}

/// What a program keeps of its station over the installations.
pub(crate) struct Kept<'t, 'p, X: Composed, W, F, const GROUPS: usize, const MACHINE: usize> {
    answers: &'t mut Answers<'p, Caps<X>>,
    book: Book,
    /// It goes on over a turn, and never over an installation: that retires with its end.
    curve: InWork<'p, Question<StationAsker>, Completion<StationAsker>>,
    drops: &'t mut W,
    machine: &'t mut Ground<MACHINE>,
    config: F,
    policy: &'t StationPolicy,
}

impl<'t, 'p, X, W, F, const GROUPS: usize, const MACHINE: usize>
    Kept<'t, 'p, X, W, F, GROUPS, MACHINE>
where
    X: Composed,
    F: Fn() -> StaConfig<X::Channel>,
{
    pub(crate) const fn new(
        answers: &'t mut Answers<'p, Caps<X>>,
        drops: &'t mut W,
        machine: &'t mut Ground<MACHINE>,
        config: F,
        policy: &'t StationPolicy,
    ) -> Self {
        Self {
            answers,
            book: Book::new(),
            curve: InWork::Nothing,
            drops,
            machine,
            config,
            policy,
        }
    }

    /// The station of the next installation, of what rests, and what the application asks of it.
    pub(crate) fn makes<'r, 'id>(
        &'r mut self,
        places: StationPlaces<'id, Path<'id>>,
        rest: Rest<'p, X>,
    ) -> (
        StationParts<'r, 'id, Types<'id, 'p, X>, X::Channel>,
        Application<'r, 'p, X, W>,
    ) {
        let Rest {
            station,
            block,
            link,
            pairwise,
            group,
            curve,
        } = rest;
        let permits = StationPermits {
            tickets: station,
            block,
            link,
            pairwise,
            group,
            curve,
        };
        let (machine, credits) = Station::<'r, 'id, Types<'id, 'p, X>, X::Channel>::build(
            self.machine.lay(),
            (self.config)(),
            StationResources { places, permits },
            GroupCapacity::<GROUPS>::new(),
        );
        let parts = StationParts {
            machine,
            credits,
            policy: *self.policy,
        };
        let application = Application {
            answers: self.answers,
            book: &mut self.book,
            curve: &mut self.curve,
            drops: self.drops,
        };
        (parts, application)
    }

    /// The installation is over.
    pub(crate) fn is_over(&mut self) {
        self.book.stands(Book::new().standing);
    }
}

/// The program of a station.
struct Alones<
    't,
    'p,
    X: Composed,
    W,
    F,
    const UNITS: usize,
    const GROUPS: usize,
    const MACHINE: usize,
> {
    ends: &'t mut Ends<'p, X, UNITS>,
    kept: Kept<'t, 'p, X, W, F, GROUPS, MACHINE>,
}

impl<'p, X, W, F, S, const UNITS: usize, const GROUPS: usize, const MACHINE: usize>
    program::Program<'p, S> for Alones<'_, 'p, X, W, F, UNITS, GROUPS, MACHINE>
where
    X: Composed,
    W: EventSink<StaRxError<S>>,
    F: Fn() -> StaConfig<X::Channel>,
    S: Copy,
{
    type Channel = X::Channel;
    type OfRadio = X::OfRadio;
    type Event = StaEvent;
    type Rest = Rest<'p, X>;
    type Roles<'r, 'id>
        = Alone<'r, 'id, 'p, X>
    where
        Self: 'r,
        'id: 'r;
    type Lanes<'r, 'id>
        = StationLanes<
        'r,
        'p,
        X::OfRadio,
        X::OfStation,
        X::OfUnits,
        X::Block,
        Caps<X>,
        X::Unit,
        X::Meta,
        UNITS,
    >
    where
        Self: 'r,
        'id: 'r;
    type Application<'r, 'id>
        = Application<'r, 'p, X, W>
    where
        Self: 'r,
        'id: 'r;

    fn installs<'r, 'id>(
        &'r mut self,
        places: StationPlaces<'id, Path<'id>>,
        rest: Rest<'p, X>,
    ) -> Installed<
        StationParts<'r, 'id, Types<'id, 'p, X>, X::Channel>,
        Self::Lanes<'r, 'id>,
        Application<'r, 'p, X, W>,
    >
    where
        'id: 'r,
    {
        let (parts, application) = self.kept.makes(places, rest);
        Installed {
            parts,
            lanes: StationLanes {
                radio: &mut self.ends.radio,
                station: &mut self.ends.station,
                units: &mut self.ends.units,
            },
            application,
        }
    }

    fn rests<'r, 'id>(permits: PermitsOf<'id, 'p, X>) -> Rest<'p, X>
    where
        Self: 'r,
        'id: 'r,
    {
        Rest::of(permits)
    }

    fn is_over(&mut self) {
        self.kept.is_over();
    }
}

/// What a station is made with and leaves whole.
pub struct Rest<'p, X: Composed> {
    pub station: StationTickets<StationTicket<X::OfStation>>,
    /// The block of its frames, one for the program's life.
    pub block: X::Block,
    pub link: EmptyLinkRoom<Caps<X>>,
    pub pairwise: EmptyKeyRoom,
    pub group: EmptyGroupRoom,
    pub curve: Curve<'p>,
}

impl<'p, X: Composed> Rest<'p, X> {
    /// Of what a station retired with.
    pub(crate) fn of(permits: PermitsOf<'_, 'p, X>) -> Self {
        let StationPermits {
            tickets,
            block,
            link,
            pairwise,
            group,
            curve,
        } = permits;
        Self {
            station: tickets,
            block,
            link,
            pairwise,
            group,
            curve,
        }
    }
}

/// What the task has for the program's life beside its machines' grounds.
pub struct Program<'t, 'p, X: Composed, const UNITS: usize> {
    /// The task's future borrows these and the answers, which are the most of it: they stay where they were made.
    pub ends: &'t mut Ends<'p, X, UNITS>,
    pub answers: &'t mut Answers<'p, Caps<X>>,
    pub stop: &'t mut RadioStopAnswers<'p>,
    pub rest: AtRest<'p, X>,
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
/// tells the data's level by `level`.
pub fn serve<
    't,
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
    program: Program<'t, 'p, X, UNITS>,
    grounds: Grounds<'t, ARBITER, MACHINE, CONTROLLER>,
    (config, policies): (impl Fn() -> StaConfig<X::Channel>, &'t Policies<X::Channel>),
    lent: Lent<'t, E, G, V, W>,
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
        ends,
        answers,
        stop,
        rest:
            AtRest {
                radio,
                station: tickets,
                block,
                link,
                pairwise,
                group,
                curve,
                under_the_port,
            },
        secrets: (secrets, token_curve),
        making,
        rounds,
        down,
    } = program;
    program::serve(
        Alones::<'_, '_, X, W, _, UNITS, GROUPS, MACHINE> {
            ends,
            kept: Kept::new(
                answers,
                lent.drops,
                grounds.machine,
                config,
                &policies.station,
            ),
        },
        program::AtRest {
            radio,
            roles: Rest {
                station: tickets,
                block,
                link,
                pairwise,
                group,
                curve,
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

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_core_roles_sta::machine::{BeaconRefusals, StaDisconnectReason};

    /// How the beacons are read and the channel stands is of the link that stands: another word of the link
    /// begins it anew. Each change is
    /// owed to the application, and a repetition is none.
    #[test]
    fn the_word_of_the_beacons_and_of_the_air_ends_with_its_link() {
        let mut book = Book::new();
        let refused = BeaconsStand::Refused(BeaconRefusals::NONE);
        book.beacons(refused);
        assert_eq!(book.standing.beacons, refused);
        book.say = Say::Told;
        book.beacons(refused);
        assert!(book.say == Say::Told);
        let silent = AirStands::SilentUntil(oer_portable_time_values::Instant::from_micros(9));
        book.air(silent);
        assert!(book.say == Say::Owed);
        book.say = Say::Told;
        book.air(silent);
        assert!(book.say == Say::Told);
        book.transition(Transition::Over);
        assert_eq!(book.standing.air, silent);
        assert_eq!(book.standing.beacons, refused);
        book.link(LinkStands::GivenUp(StationFailure::Station(
            StaDisconnectReason::Lost,
        )));
        assert_eq!(book.standing.beacons, BeaconsStand::Open);
        assert_eq!(book.standing.air, AirStands::Open);
        assert!(book.say == Say::Owed);
    }

    /// Each failure is counted with why it was the last, whatever the link does behind it.
    #[test]
    fn the_last_failure_is_kept_behind_the_link_that_follows() {
        let mut book = Book::new();
        let no_random = StationFailure::Station(StaDisconnectReason::NoRandom);
        for why in [StaDisconnectReason::Lost, StaDisconnectReason::NoRandom] {
            book.say = Say::Told;
            book.failed(StationFailure::Station(why));
            assert!(book.say == Say::Owed);
        }
        book.link(LinkStands::None);
        let Failures::Some { count, last } = book.standing.failures else {
            panic!("two failures")
        };
        assert_eq!((count.get(), last), (2, no_random));
    }
}
