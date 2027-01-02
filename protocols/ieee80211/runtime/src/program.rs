//! The task that has a radio's controller, on the application's level, whatever the roles of the radio are: one
//! installation behind the other, each until the application stops it.
//!
//! What is a role's is its [`Program`]: what it keeps over the installations, and what it makes of that for each. What the
//! application asks of the role is the [`Application`] of that. The order of a turn is here alone.
//!
//! The stop of the radio is no role's: it is asked of this task ([`RadioStop`]).

use core::convert::Infallible;
use core::future::{Future, pending, poll_fn};
use core::mem::MaybeUninit;
use core::task::{Context, Poll};

use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_hand_over::QueueNotify;
use oer_portable_memory_hand_over::exchange::{Answering, Asking, Exchange};
use oer_portable_memory_placement::{Ground, pinned};
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_contracts_clock::Timer;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{ArbiterPool, InstanceChannel, Signal};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, CheckedArbiterPolicy, StationPlaces};
use oer_protocols_ieee80211_core_controller::failing::RadioPolicy;
use oer_protocols_ieee80211_core_controller::permission::kind;
use oer_protocols_ieee80211_core_controller::{Command, Controller, Permissions, Retired, Roles};
use oer_protocols_ieee80211_core_installation::keeper::RadioTickets;
use oer_protocols_radio_contracts_installation::{Child, LocalId, Root, branded};

use crate::asks::{InWork, Permit, give, woken_or};
use crate::controller::{Above, Beside, Lanes, turn};
use crate::radio::RadioTicket;
use crate::secret::Making;
use crate::turns::give_way;

/// The application's end of the one question that is the radio's and no role's: to stop it, whatever its roles do.
///
/// It ends the installation: every role that runs ends (a link with a word to its network, a network with one to each
/// client), and then all that is under the port is taken down. What the roles knew of their networks is forgotten with
/// it: the next installation is there at once, its radio off. While the radio goes down no role begins anything: what is
/// asked of one meanwhile waits for the next installation, and makes its whole start. What a role ends by itself, a link or
/// a network, stops no radio for good: that is this one's alone.
pub type RadioStop<'d> = Asking<'d, (), ()>;
/// The end of the task that answers it.
pub type RadioStopAnswers<'d> = Answering<'d, (), ()>;
/// Their place.
pub type RadioStopDesk = Exchange<(), ()>;

/// The pools of the controller's installation: the arbiter's, and the station's configuration.
type Pools = (ArbiterPool, ());
/// The installation `'id` of a controller.
pub(crate) type Installation<'id> = Root<LocalId<'id>>;
/// The arbiter's pool of it.
pub(crate) type Path<'id> = Child<Installation<'id>, 0>;

/// What a role has of one installation.
pub(crate) struct Installed<P, L, A> {
    /// What its controller is made of.
    pub(crate) parts: P,
    /// The controller's ends of its lanes, the radio's and the units' among them.
    pub(crate) lanes: L,
    pub(crate) application: A,
}

/// The roles of a program whose places live for `'p`, over engines that stop with `S`: what the task keeps of them over its
/// installations.
pub(crate) trait Program<'p, S> {
    type Channel: InstanceChannel;
    /// The brand of the radio's lane.
    type OfRadio;
    /// What the machines report.
    type Event: Copy;
    /// What an installation is made of and leaves whole.
    type Rest;
    type Roles<'r, 'id>: Roles<'id, Channel = Self::Channel, ArbiterPath = Path<'id>, Event = Self::Event>
    where
        Self: 'r,
        'id: 'r;
    type Lanes<'r, 'id>: Lanes<'id, Self::Roles<'r, 'id>, RadioTicket<Self::OfRadio>>
    where
        Self: 'r,
        'id: 'r;
    type Application<'r, 'id>: Application<'id, Self::Roles<'r, 'id>, S>
    where
        Self: 'r,
        'id: 'r;

    /// The roles of the next installation, of what rests. `places` are a station's, of the arbiter.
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
        'id: 'r;

    /// What rests, of what the roles retired with.
    fn rests<'r, 'id>(permits: <Self::Roles<'r, 'id> as Roles<'id>>::Permits) -> Self::Rest
    where
        Self: 'r,
        'id: 'r;

    /// The installation is over, and all under the port is down.
    fn is_over(&mut self);
}

/// What an application asks of the roles `R` of one installation, and is told of them.
pub(crate) trait Application<'id, R: Roles<'id>, S> {
    /// Its permissions, each here while nothing that was asked by it is in work.
    type Permits;
    /// A question that came and has its permission.
    type Next: Copy;

    fn permits(permissions: R::Permissions) -> Self::Permits;
    /// What it asks next. Each end whose question is not in work has this task as the one that its next question wakes.
    fn asked(&mut self, permits: &Self::Permits, cx: &mut Context<'_>) -> Option<Self::Next>;
    /// Give the command of `next`, which spends its permission, to `takes`: what the controller said of it.
    fn command(
        &mut self,
        permits: &mut Self::Permits,
        next: Self::Next,
        takes: impl FnOnce(R::Ask<'_>) -> Result<(), R::Refused>,
    ) -> Option<Result<(), R::Refused>>;
    fn refused(&mut self, permits: &mut Self::Permits, refused: R::Refused);
    fn told(&mut self, permits: &mut Self::Permits, told: R::Told, now: Instant);
    /// As [`Above::dropped`].
    fn dropped(&mut self, why: R::Dropped<S>);
    /// As [`Above::compute`].
    fn compute(&mut self, operation: R::Operation<'_>, cx: &mut Context<'_>);
    /// As [`Above::completion`].
    fn completion(&mut self, cx: &mut Context<'_>) -> Option<R::Completion>;
    /// Answer where the roles stand, to who asks and was not told.
    fn tells(&mut self, cx: &mut Context<'_>);
}

/// What the application asks next.
#[derive(Clone, Copy)]
enum Next<N> {
    Nothing,
    Role(N),
    Stop,
}

/// Whether the controller goes on.
enum Life<'id, T, P, D> {
    Serves,
    Retired(Retired<'id, T, P, D>),
}

/// The application's level around the controller, for one turn, over what a role has of it: the application `A`, with its
/// permits `Q`.
struct Around<'t, 'c, 'p, 'id, A, Q, N, T, P, D> {
    application: &'t mut A,
    permits: &'t mut Q,
    stop: &'t mut Permit<'id, kind::Shutdown>,
    next: Next<N>,
    under: &'t mut InWork<'p, D, ()>,
    down: D,
    life: &'t mut Life<'id, T, P, Asking<'p, D, ()>>,
    now: Instant,
    cx: &'t mut Context<'c>,
}

impl<'p, 'id, R, A, T, D, S> Above<'id, R, T, S>
    for Around<'_, '_, 'p, 'id, A, A::Permits, A::Next, T, R::Permits, D>
where
    R: Roles<'id>,
    A: Application<'id, R, S>,
    D: Copy,
{
    type Down = Asking<'p, D, ()>;

    fn command(
        &mut self,
        takes: impl FnOnce(Command<'id, R::Ask<'_>>) -> Result<(), R::Refused>,
    ) -> Option<Result<(), R::Refused>> {
        match core::mem::replace(&mut self.next, Next::Nothing) {
            Next::Nothing => None,
            Next::Role(next) => self
                .application
                .command(self.permits, next, |ask| takes(Command::Role(ask))),
            Next::Stop => Some(takes(Command::ShutDown(self.stop.take()?))),
        }
    }

    fn refused(&mut self, refused: R::Refused) {
        self.application.refused(self.permits, refused);
    }

    fn told(&mut self, told: R::Told) {
        self.application.told(self.permits, told, self.now);
    }

    fn dropped(&mut self, why: R::Dropped<S>) {
        self.application.dropped(why);
    }

    fn compute(&mut self, operation: R::Operation<'_>) {
        self.application.compute(operation, self.cx);
    }

    fn completion(&mut self) -> Option<R::Completion> {
        self.application.completion(self.cx)
    }

    fn take_down(&mut self, end: Self::Down) {
        self.under.ask(end, self.down, self.cx);
    }

    fn is_down(&mut self) -> Option<Self::Down> {
        self.under.answer(self.cx).map(|(_, end)| end)
    }

    fn retired(&mut self, retired: Retired<'id, T, R::Permits, Self::Down>) {
        *self.life = Life::Retired(retired);
    }
}

/// What an installation of the roles that rest as `R` is made with and leaves whole.
pub(crate) struct AtRest<'p, OfRadio, R, D> {
    pub(crate) radio: RadioTickets<RadioTicket<OfRadio>>,
    pub(crate) roles: R,
    /// The right to ask the owner of what is under the port.
    pub(crate) under_the_port: Asking<'p, D, ()>,
}

/// What the task has for the program's life, whatever its roles are.
pub(crate) struct Whole<
    't,
    'p,
    C: InstanceChannel,
    D,
    const ARBITER: usize,
    const CONTROLLER: usize,
> {
    pub(crate) arbiter: &'t mut Ground<ARBITER>,
    pub(crate) controller: &'t mut Ground<CONTROLLER>,
    /// By which the application ends an installation.
    pub(crate) stop: &'t mut RadioStopAnswers<'p>,
    /// The secrets are made beside all of it, also where there is no installation.
    pub(crate) secrets: &'t mut Making<'p>,
    /// What the owner of all under the port is asked, to take it down.
    pub(crate) down: D,
    /// Lent: what is moved into an installation lies in each future around it.
    pub(crate) policy: &'t CheckedArbiterPolicy<C>,
    pub(crate) failing: &'static RadioPolicy,
}

/// What each turn is lent for the program's life.
pub(crate) struct Lent<'t, E, G, V> {
    pub(crate) engines: &'t mut E,
    pub(crate) random: &'t mut G,
    /// What the machines report goes there.
    pub(crate) events: V,
}

/// Serve the application of `program` for good. This task is told by `told` of what goes up its lanes, and tells the data's
/// level by `level`.
pub(crate) fn serve<'p, P, D, E, G, V, const ARBITER: usize, const CONTROLLER: usize>(
    mut program: P,
    mut rest: AtRest<'p, P::OfRadio, P::Rest, D>,
    whole: Whole<'_, 'p, P::Channel, D, ARBITER, CONTROLLER>,
    mut lent: Lent<'_, E, G, V>,
    (told, level): (&impl QueueNotify, &impl QueueNotify),
    timer: &impl Timer,
) -> impl Future<Output = Infallible>
where
    P: Program<'p, E::Stop>,
    D: Copy + 'p,
    E: Engines,
    G: RandomSource,
    V: EventSink<P::Event>,
{
    let Whole {
        arbiter,
        controller,
        stop,
        secrets,
        down,
        policy,
        failing,
    } = whole;
    // Apart from the call, which keeps nothing of its own: what is named here lies in the future once.
    async move {
        // It goes on over a turn, and never over an installation: that retires with its end.
        let mut under = InWork::Nothing;
        loop {
            rest = {
                let (program, stop, under) = (&mut program, &mut *stop, &mut under);
                let (arbiter, controller) = (&mut *arbiter, &mut *controller);
                let secrets = &mut *secrets;
                let (engines, random) = (&mut *lent.engines, &mut *lent.random);
                let events = &mut lent.events;
                pinned!(
                    installed = branded::<Pools, _>(async move |mint, _grant| {
                        let (authority, ()) = mint.into_pools();
                        let place: &mut MaybeUninit<Arbiter<'_, P::Channel, Path<'_>>> =
                            arbiter.lay();
                        let (arbiter, places) = Arbiter::place(place, *policy, authority);
                        let AtRest {
                            radio,
                            roles,
                            under_the_port,
                        } = rest;
                        let Installed {
                            parts,
                            mut lanes,
                            mut application,
                        } = program.installs(places, roles);
                        let place: &mut MaybeUninit<
                            Controller<'_, '_, P::Roles<'_, '_>, RadioTicket<P::OfRadio>, _>,
                        > = controller.lay();
                        let (mut controller, permissions) = Controller::place(
                            place,
                            arbiter,
                            parts,
                            radio,
                            (failing, under_the_port),
                        );
                        let Permissions { roles, shutdown } = permissions;
                        let mut permits = P::Application::permits(roles);
                        let mut shutdown = Permit::Here(shutdown);
                        loop {
                            let mut life = Life::Serves;
                            let turned = poll_fn(|cx| {
                                // Before anything is looked into: what comes from here on wakes this task.
                                told.register(cx);
                                // Its Stop first, and behind that nothing of this controller.
                                let mut next = Next::Nothing;
                                if shutdown.is_here() {
                                    if let Some(asked) = application.asked(&permits, cx) {
                                        next = Next::Role(asked);
                                    }
                                    if stop.poll_arrived(cx).is_ready() {
                                        next = Next::Stop;
                                    }
                                }
                                let now = timer.now();
                                let mut above = Around {
                                    application: &mut application,
                                    permits: &mut permits,
                                    stop: &mut shutdown,
                                    next,
                                    under,
                                    down,
                                    life: &mut life,
                                    now,
                                    cx,
                                };
                                let mut beside = Beside {
                                    engines,
                                    random,
                                    events,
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
                                    roles: P::rests(retired.roles),
                                    under_the_port: retired.down,
                                };
                                return (((), ()), rest);
                            }
                            let made = poll_fn(|cx| {
                                application.tells(cx);
                                Poll::Ready(secrets.turn(engines, cx))
                            })
                            .await;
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
            program.is_over();
            give(stop, ());
        }
    }
}
