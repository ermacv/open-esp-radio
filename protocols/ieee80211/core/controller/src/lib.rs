#![no_std]
#![forbid(unsafe_code)]
//! The radio's controller: one machine a radio, on the application's level. It decides what has no
//! deadline of the air: whether the radio runs and for whom, what is tried again and when, and what the
//! application is told.
//!
//! It composes the arbiter and the machines of the roles that a radio has ([`Roles`], a closed set) with
//! the application's policies. It holds no right of the radio: what it wants goes down as a command, and
//! that one's end comes back up. It reads no clock and no lane: its pump gives it one input at a time and
//! carries out one step at a time (`oer-protocols-ieee80211-runtime`, `controller`).
//!
//! **The end of a run** is heard as every other ([`Controller::radio_ended`]) and acted on behind them
//! ([`Controller::ends_read`]): what a role's command achieved in a run was given before that run's end,
//! so whoever read the run's end has it already.

use core::mem::MaybeUninit;

use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_protocols_ieee80211_contracts_lower_mac::{InstanceChannel, SupportedChannel};
use oer_protocols_ieee80211_core_arbiter::{Arbiter, ArbiterAction, ArbiterEnd, MoveDone};
use oer_protocols_ieee80211_core_installation::Unreached;
use oer_protocols_ieee80211_core_installation::keeper::{RadioCommand, RadioEnded, RadioTickets};
use oer_protocols_ieee80211_core_installation::mover::{Move, Window};
use oer_protocols_radio_contracts_installation::PoolPath;

pub mod access_point;
pub mod both;
pub mod clients;
pub mod failing;
pub mod permission;
mod radio;
pub mod retry;
pub mod station;

use failing::{Failing, RadioFailure, RadioPolicy, Verdict};
use permission::{Permission, kind};
use radio::{Heard, Radio};

/// What a role's machine is lent for a step: the engines and the source of random octets.
pub struct Lent<'l, E, R> {
    pub engines: &'l mut E,
    pub random: &'l mut R,
}

mod sealed {
    pub trait Sealed {}
}
use sealed::Sealed;

/// Whether the radio serves the roles.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum On {
    Runs,
    Off,
    /// It failed, and is not asked to run before then.
    Pauses(Instant),
}

/// What the roles want of the radio.
#[doc(hidden)]
pub enum Wants<C> {
    /// It is to run, on this channel first; nothing of a run before is out.
    Run(C),
    /// What it does is enough for now.
    Enough,
    /// Something of theirs is out, whose end is waited for first.
    Out,
    /// Nobody needs it, and nothing of theirs is out.
    Nothing,
    /// The same of roles that ended their run and begin no other.
    Gone(AllHome),
}

/// The proof that nothing of the roles' is with the engine: every ticket of their lanes is here, every room
/// and every block. An installation is released by this alone, since nothing is asked behind that.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct AllHome(());

impl AllHome {
    /// Of a station and an access point, each with its own.
    pub(crate) const fn of_both(_station: Self, _access_point: Self) -> Self {
        Self(())
    }
}

/// One step of the roles.
#[doc(hidden)]
pub enum Step<O, T, P> {
    Orders(O),
    Tells(T),
    Computes(P),
    /// Something changed, and there may be more.
    Again,
    Rests,
}

/// The roles of a radio, a closed set: a station alone ([`station::StationAlone`]), an access point alone,
/// or both. A role that a radio has not is no field of its controller.
///
/// Its functions are the controller's: nobody else has a value to call them on.
pub trait Roles<'id>: Sealed {
    /// What they are made of: the handles of their machines, and the policies.
    type Parts;
    type Channel: InstanceChannel;
    type ArbiterPath: PoolPath;
    /// What the application asks of them, with what it lends for that.
    type Ask<'a>;
    /// What was not taken, with why.
    type Refused;
    /// The application's permissions, one a kind of [`Self::Ask`].
    type Permissions;
    /// What the application is told.
    type Told;
    /// A command to the engine, in one of their lanes.
    type Order;
    /// The end of one.
    type Ended;
    /// A received frame of theirs, lent by their lane.
    type Unit<'u>;
    /// Why one was dropped, an engine that stopped with `S` among the reasons.
    type Dropped<S>;
    /// What the curve engine is asked, with the right to ask it, and what it answers, with that right again:
    /// nobody asks while it is out.
    type Operation<'a>
    where
        Self: 'a;
    type Completion;
    /// What their machines say to the diagnostics.
    type Event: Copy;
    /// What their lanes' tickets and memory go back as, once the installation is released.
    type Permits;

    #[doc(hidden)]
    fn of(parts: Self::Parts) -> Self;
    #[doc(hidden)]
    fn permissions(&self) -> Self::Permissions;
    #[doc(hidden)]
    fn command(&mut self, ask: Self::Ask<'_>, life: Stays) -> Result<(), Self::Refused>;
    /// Nobody wants any of them any more.
    #[doc(hidden)]
    fn goes_down(&mut self);
    #[doc(hidden)]
    fn ended(&mut self, now: Instant, ended: Self::Ended, events: &mut impl EventSink<Self::Event>);
    /// Take what the arbiter decided; a move of the radio is given back as the radio is asked for it,
    /// `None` when it is not to be asked.
    #[doc(hidden)]
    fn arbitrated(
        &mut self,
        now: Instant,
        action: ArbiterAction<'id, Self::Channel, Self::ArbiterPath>,
        arbiter: &mut Arbiter<'id, Self::Channel, Self::ArbiterPath>,
        events: &mut impl EventSink<Self::Event>,
    ) -> Arbitrated<PortChannel<Self::Channel>>;
    #[doc(hidden)]
    fn receive<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        unit: Self::Unit<'_>,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<Self::Event>,
    ) -> Result<(), Self::Dropped<E::Stop>>;
    #[doc(hidden)]
    fn computed<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        completion: Self::Completion,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<Self::Event>,
    );
    /// Act on the deadlines that are over.
    #[doc(hidden)]
    fn due(&mut self, now: Instant, events: &mut impl EventSink<Self::Event>);
    #[doc(hidden)]
    fn deadline(&self) -> Option<Instant>;
    /// The radio's last move ended so.
    #[doc(hidden)]
    fn moved(&mut self, done: MoveDone);
    #[doc(hidden)]
    fn not_started(&mut self, now: Instant, on: On, why: Unreached);
    /// The radio failed for the last time: each role that is wanted is given up, before it hears of that failure.
    #[doc(hidden)]
    fn radio_off(&mut self, why: RadioFailure);
    /// The run is over: each of them ends it.
    #[doc(hidden)]
    fn run_over(
        &mut self,
        now: Instant,
        on: On,
        by: ArbiterEnd,
        arbiter: &mut Arbiter<'id, Self::Channel, Self::ArbiterPath>,
    );
    #[doc(hidden)]
    fn wants(&self) -> Wants<Self::Channel>;
    #[doc(hidden)]
    fn step<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        on: On,
        arbiter: &mut Arbiter<'id, Self::Channel, Self::ArbiterPath>,
        lent: Lent<'_, E, R>,
        events: &mut impl EventSink<Self::Event>,
    ) -> Step<Self::Order, Self::Told, Self::Operation<'_>>;
    /// Those of a run that is over begin anew, for the next one.
    #[doc(hidden)]
    fn begins_anew(&mut self);
    /// Nobody wants them any more: one whose last run is over begins no other.
    #[doc(hidden)]
    fn begins_no_more(&mut self);
    /// Their permits, of roles that begin no more.
    #[doc(hidden)]
    fn gives(&mut self) -> Option<Self::Permits>;
}

/// A channel as the port is tuned to it.
pub type PortChannel<C> = SupportedChannel<<C as InstanceChannel>::Caps>;

/// The move of the port to `to`, from `from` on, where it stays.
fn stays<C: InstanceChannel>(to: C, from: Instant) -> Move<PortChannel<C>> {
    Move::Home {
        to: to.supported(),
        window: begins(from),
    }
}

/// The same to a channel of the primary that it stands on.
fn widens<C: InstanceChannel>(to: C, from: Instant) -> Move<PortChannel<C>> {
    Move::Widens {
        to: to.supported(),
        window: begins(from),
    }
}

/// From `from` on.
const fn begins(from: Instant) -> Window {
    Window {
        not_before: from,
        // Nobody waits for it at a time of its own.
        not_after: Instant::from_micros(u64::MAX),
    }
}

/// Whether the controller goes on.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stays {
    Lives,
    ShutsDown,
}

/// What a decision of the arbiter's comes to.
#[doc(hidden)]
pub enum Arbitrated<C> {
    /// A role took it.
    Taken,
    /// The radio is to be asked for this, in the port's channels.
    Moves(Move<C>),
    /// The radio is asked for nothing: the move does not begin.
    StaysHere,
}

/// What the application asks of the controller.
#[must_use = "a command holds its permission"]
pub enum Command<'id, A> {
    /// Of a role.
    Role(A),
    /// Everything is to end, and the installation to be released.
    ShutDown(Permission<'id, kind::Shutdown>),
}

/// The application's permissions, as the controller is made.
#[must_use = "the application asks by them alone"]
pub struct Permissions<'id, P> {
    pub roles: P,
    pub shutdown: Permission<'id, kind::Shutdown>,
}

/// What is left of a controller whose installation is released: what its lanes are put together of
/// again.
#[must_use = "the lanes end whole with these"]
pub struct Retired<'id, T, P, D> {
    pub shutdown: Permission<'id, kind::Shutdown>,
    pub radio: RadioTickets<T>,
    pub roles: P,
    /// The right to have all under the port taken down.
    pub down: D,
}

/// One step of the controller's, for its pump to carry out before it asks for the next.
#[must_use = "carry the step out before the next"]
pub enum Action<'a, 'id, R: Roles<'id> + 'a, T, D> {
    /// To the radio's lane.
    Radio(RadioCommand<T, PortChannel<R::Channel>>),
    /// To a role's lane.
    Role(R::Order),
    /// To the curve engine, whose answer is [`Controller::computed`].
    Compute(R::Operation<'a>),
    /// All that is under the port is to be taken down, no run being there. The right to
    /// ask for it comes back by [`Controller::is_down`], and the radio is not asked to run before.
    TakeDown(D),
    /// To the application.
    Tell(R::Told),
    /// The last one: the installation is released.
    Retired(Retired<'id, T, R::Permits, D>),
    /// Nothing to carry out, and there may be more.
    Again,
}

/// The controller of a radio with the roles `R`, over tickets `T` of the radio's lane, with the right `D` to
/// have all under the port taken down.
pub struct Controller<'a, 'id, R: Roles<'id>, T, D> {
    arbiter: &'a mut Arbiter<'id, R::Channel, R::ArbiterPath>,
    radio: Radio<T, R::Channel>,
    failing: Failing<D>,
    roles: R,
    life: Life<'id>,
    decided: Decided<'id, R::Channel, R::ArbiterPath>,
}

/// What the arbiter decided on a step in which the roles came to rest: a role gives its channel back
/// within its own step, so the arbiter is asked behind it too. The next step carries it out.
enum Decided<'id, C, P: PoolPath> {
    Nothing,
    This(ArbiterAction<'id, C, P>),
}

/// Whether the application still has a use for the controller.
enum Life<'id> {
    Lives,
    /// It asked for the end.
    ShutsDown(Permission<'id, kind::Shutdown>),
    /// It has it.
    Over,
}

impl<'a, 'id, R: Roles<'id>, T, D> Controller<'a, 'id, R, T, D> {
    /// The controller of a stopped radio, made in `place`, where it stays, of the `roles` and of the
    /// tickets of the radio's lane, with the application's permissions; a radio that fails is tried again by
    /// `policy`, and `down` is the right to have all under it taken down. Nothing is wanted yet.
    pub fn place<'p>(
        place: &'p mut MaybeUninit<Self>,
        arbiter: &'a mut Arbiter<'id, R::Channel, R::ArbiterPath>,
        roles: R::Parts,
        tickets: RadioTickets<T>,
        (policy, down): (&'static RadioPolicy, D),
    ) -> (Occupied<'p, Self>, Permissions<'id, R::Permissions>) {
        let controller = Occupied::fill(
            place,
            Self {
                arbiter,
                radio: Radio::Off(tickets),
                failing: Failing::new(policy, down),
                roles: R::of(roles),
                life: Life::Lives,
                decided: Decided::Nothing,
            },
        );
        let permissions = Permissions {
            roles: controller.roles.permissions(),
            shutdown: Permission::new(),
        };
        (controller, permissions)
    }

    /// Take the application's `command`.
    ///
    /// # Errors
    ///
    /// The role does not take it: it comes back, and nothing changed. A shutdown is always taken.
    pub fn command(&mut self, command: Command<'id, R::Ask<'_>>) -> Result<(), R::Refused> {
        match command {
            Command::Role(ask) => {
                let life = match self.life {
                    Life::Lives => Stays::Lives,
                    Life::ShutsDown(_) | Life::Over => Stays::ShutsDown,
                };
                self.roles.command(ask, life)
            }
            Command::ShutDown(permission) => {
                self.life = Life::ShutsDown(permission);
                self.roles.goes_down();
                Ok(())
            }
        }
    }

    /// Hear the next end of the radio's lane. All that lies there is heard before any other lane is
    /// looked into; the end of a run has its effect with [`Self::ends_read`].
    pub fn radio_ended(&mut self, now: Instant, ended: RadioEnded<T>) {
        match self.radio.hear(ended) {
            Heard::Nothing => {}
            Heard::Started(on) => {
                self.failing.started(now);
                self.arbiter.begins(on);
            }
            Heard::NotStarted(why) => {
                let on = self.radio_failed(now, RadioFailure::Start(why));
                self.roles.not_started(now, on, why);
            }
            Heard::Moved => self.moved(MoveDone::Moved),
            Heard::NotBegun => self.moved(MoveDone::NotBegun),
            Heard::Woke(open) => self.arbiter.woke(open),
        }
    }

    /// Hear the end of a role's command.
    pub fn role_ended(
        &mut self,
        now: Instant,
        ended: R::Ended,
        events: &mut impl EventSink<R::Event>,
    ) {
        self.roles.ended(now, ended, events);
    }

    /// Each lane was looked into: a run whose end was heard is over for the roles now.
    pub fn ends_read(&mut self, now: Instant) {
        if let Some(by) = self.radio.fell() {
            self.arbiter.ends(by);
            let on = match by {
                ArbiterEnd::PortFailed => self.radio_failed(now, RadioFailure::RunOver),
                ArbiterEnd::Stopped => {
                    self.failing.halted();
                    On::Off
                }
            };
            self.roles.run_over(now, on, by, self.arbiter);
        }
    }

    /// The radio failed: what that is for the roles, which are given up behind the last failure.
    fn radio_failed(&mut self, now: Instant, why: RadioFailure) -> On {
        match self.failing.failed(now) {
            Verdict::Again(from) => On::Pauses(from),
            Verdict::Off => {
                self.roles.radio_off(why);
                On::Off
            }
        }
    }

    /// All under the port is down, which [`Action::TakeDown`] asked for: the right to ask is back, which comes
    /// with the answer alone, and with an owner that is gone, who took all of it down as it went.
    pub fn is_down(&mut self, now: Instant, down: D) {
        self.failing.is_down(down);
        self.failing.due(now);
    }

    /// Take a received frame. A turn takes as many as their lane has tickets at the most, for they come
    /// from the air and anybody sends them.
    ///
    /// # Errors
    ///
    /// Why it was dropped, for the diagnostics: the controller changed by what of it was read.
    pub fn receive<E: Engines, N: RandomSource>(
        &mut self,
        now: Instant,
        unit: R::Unit<'_>,
        lent: Lent<'_, E, N>,
        events: &mut impl EventSink<R::Event>,
    ) -> Result<(), R::Dropped<E::Stop>> {
        self.roles.receive(now, unit, lent, events)
    }

    /// Take the answer of the curve engine.
    pub fn computed<E: Engines, N: RandomSource>(
        &mut self,
        now: Instant,
        completion: R::Completion,
        lent: Lent<'_, E, N>,
        events: &mut impl EventSink<R::Event>,
    ) {
        self.roles.computed(now, completion, lent, events);
    }

    /// Act on the deadlines that are over at `now`.
    pub fn due(&mut self, now: Instant, events: &mut impl EventSink<R::Event>) {
        self.failing.due(now);
        self.roles.due(now, events);
    }

    /// When the controller wants a turn though nothing comes.
    pub fn deadline(&self) -> Option<Instant> {
        [
            self.roles.deadline(),
            self.arbiter.poll_deadline(),
            self.failing.deadline(),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The next step at `now`; `None` when nothing is left until an input or [`Self::deadline`].
    pub fn step<E: Engines, N: RandomSource>(
        &mut self,
        now: Instant,
        lent: Lent<'_, E, N>,
        events: &mut impl EventSink<R::Event>,
    ) -> Option<Action<'_, 'id, R, T, D>> {
        // What the arbiter owes goes first: a role's step may wait for it.
        let decided = match core::mem::replace(&mut self.decided, Decided::Nothing) {
            Decided::This(action) => Some(action),
            Decided::Nothing => self.arbiter.poll_action(now),
        };
        if let Some(action) = decided {
            return Some(
                match self.roles.arbitrated(now, action, self.arbiter, events) {
                    Arbitrated::Taken => Action::Again,
                    Arbitrated::Moves(order) => match self.radio.moves(order) {
                        Some(command) => Action::Radio(command),
                        None => self.not_begun(),
                    },
                    Arbitrated::StaysHere => self.not_begun(),
                },
            );
        }
        if let Life::Lives = self.life {
            self.roles.begins_anew();
        }
        if let Life::ShutsDown(_) = self.life {
            self.roles.begins_no_more();
        }
        // One that shuts down releases the installation, and what is under it is the application's then.
        if let Life::Lives = self.life
            && let Some(right) = self.failing.goes_down()
        {
            return Some(Action::TakeDown(right));
        }
        if let Some(command) = self.asks_the_radio(now) {
            return Some(Action::Radio(command));
        }
        if let Some(retired) = self.retires() {
            return Some(Action::Retired(retired));
        }
        let on = if self.radio.serves() {
            On::Runs
        } else {
            match self.failing.holds() {
                Some(until) => On::Pauses(until),
                None => On::Off,
            }
        };
        match self.roles.step(now, on, self.arbiter, lent, events) {
            Step::Orders(order) => Some(Action::Role(order)),
            Step::Tells(told) => Some(Action::Tell(told)),
            Step::Computes(operation) => Some(Action::Compute(operation)),
            Step::Again => Some(Action::Again),
            Step::Rests => self.arbiter.poll_action(now).map(|action| {
                self.decided = Decided::This(action);
                Action::Again
            }),
        }
    }

    fn not_begun<'s>(&mut self) -> Action<'s, 'id, R, T, D>
    where
        R: 's,
    {
        self.moved(MoveDone::NotBegun);
        Action::Again
    }

    fn moved(&mut self, done: MoveDone) {
        self.arbiter.moved(done);
        self.roles.moved(done);
    }

    /// What the radio is asked for the roles: to run for one that is tried, and to stop when no one of
    /// them needs it. A command of a role's that is out is waited for in either case, and so is what holds a
    /// radio back that failed.
    fn asks_the_radio(&mut self, now: Instant) -> Option<RadioCommand<T, PortChannel<R::Channel>>> {
        match (self.roles.wants(), &self.life) {
            (Wants::Run(on), Life::Lives) if self.failing.holds().is_none() => {
                self.radio.run(on, on.supported())
            }
            (Wants::Nothing, Life::Lives) => self.radio.halt(),
            (Wants::Nothing, Life::ShutsDown(_)) => {
                if self.radio.is_off() {
                    // There is no run: they end as behind one, which gives their permits.
                    self.roles
                        .run_over(now, On::Off, ArbiterEnd::Stopped, self.arbiter);
                }
                self.radio.halt()
            }
            (Wants::Gone(home), Life::ShutsDown(_)) => self.radio.release(home),
            (Wants::Run(_) | Wants::Enough | Wants::Out | Wants::Nothing | Wants::Gone(_), _) => {
                None
            }
        }
    }

    /// The installation is released: everything goes back.
    fn retires(&mut self) -> Option<Retired<'id, T, R::Permits, D>> {
        if !self.radio.is_released()
            || !matches!(self.life, Life::ShutsDown(_))
            // Its end comes to this controller yet.
            || self.failing.awaits_down()
        {
            return None;
        }
        let roles = self.roles.gives()?;
        let radio = self.radio.gives()?;
        let down = self.failing.gives()?;
        match core::mem::replace(&mut self.life, Life::Over) {
            Life::ShutsDown(shutdown) => Some(Retired {
                shutdown,
                radio,
                roles,
                down,
            }),
            Life::Lives | Life::Over => None,
        }
    }
}
