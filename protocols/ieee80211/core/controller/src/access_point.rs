//! The access point's side: whether the application wants a network, its attempts by the restart policy,
//! and what its machine is asked for that.
//!
//! The arbiter alone says when the network starts and stops, and where: the controller tells it that the
//! network is wanted, or is no more ([`Arbiter::want_access_point`]), and gives its machine what the arbiter
//! commands.

use core::convert::Infallible;
use core::marker::PhantomData;

use oer_portable_crypto_contracts_engine::curve::{Completion, Operation};
use oer_portable_crypto_contracts_engine::engines::Engines;
use oer_portable_crypto_contracts_engine::random::RandomSource;
use oer_portable_memory_placement::Occupied;
use oer_portable_records_contracts_events::EventSink;
use oer_portable_time_values::Instant;
use oer_portable_values_bounded::Index;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_lower_mac::{
    BssChannel, Ieee80211Capabilities, SignalMetadata,
};
use oer_protocols_ieee80211_core_arbiter::{
    AccessPointCommand, AccessPointFact, Arbiter, ArbiterAction, ArbiterEnd, MoveDone, MoveOrder,
};
use oer_protocols_ieee80211_core_datapath::engine::{
    AccessPointTickets, Announced, BssCommand, BssEnd, ClientCommand, ClientEnd,
    NotStarted as BssNotStarted, QueryCommand, QueryEnd, Switches, WatchCommand, WatchEnd,
};
use oer_protocols_ieee80211_core_installation::Unreached;
use oer_protocols_ieee80211_core_installation::mover::{BssMove, Move};
use oer_protocols_ieee80211_core_roles_ap::machine::{
    AccessPoint, AccessPointPermits, AccessPointTypes, ApAction, ApDrop, ApLeaveCause, ApLent,
    ApNotServing, ApNotice, ApReceived, ApStartRefused,
};
use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
use oer_protocols_ieee80211_core_security_rsn::sae::responder::ResponderAsker;
use oer_protocols_ieee80211_core_upper_mac::receive::Integrity;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::security::LinkSecurity;
use oer_protocols_radio_contracts_installation::PoolPath;

use crate::failing::RadioFailure;
use crate::permission::{Asked, Permission, kind};
use crate::retry::{Failed, RetryPolicy, Tries, Wish};
use crate::{AllHome, Arbitrated, Lent, On, PortChannel, Roles, Sealed, Stays, Step, Wants, stays};

type BssTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Bss;
type ClientTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Client;
type QueryTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Query;
type WatchTicket<T> = <<T as AccessPointTypes>::Tickets as AccessPointTickets>::Watch;

/// The application's policy of an access point.
pub struct AccessPointPolicy<K: 'static> {
    /// What failed, and what follows a failure.
    pub retry: &'static RetryPolicy,
    /// Where the network is without a station's link to follow.
    pub on: BssChannel<K>,
}

/// What the application asks of an access point.
#[must_use = "a command holds its permission"]
#[derive(Debug)]
pub enum AccessPointAsk<'a, 'id, const CLIENTS: usize> {
    /// This network is to run. What it has is a copy.
    Start(Permission<'id, kind::Start>, &'a ApProfile<CLIENTS>),
    /// No network is to run. It is taken in every state.
    Stop(Permission<'id, kind::Stop>),
    /// The client of this address is to go.
    Remove(Permission<'id, kind::Remove>, IndividualAddress),
}

/// A command of an access point by its kind, with the permission that it was asked by.
#[must_use = "it holds a permission"]
#[derive(Debug)]
pub enum AccessPointAsked<'id> {
    Start(Permission<'id, kind::Start>),
    Stop(Permission<'id, kind::Stop>),
    Remove(Permission<'id, kind::Remove>),
}

/// What a removal came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Removed {
    /// The client leaves: [`AccessPointTold::Left`] follows, as it is told of its end, for which one that sleeps is waited for.
    Leaves,
    /// No client has the address, or it leaves already.
    NotThere,
}

/// Its permissions, as its controller is made.
#[must_use = "the application asks by them alone"]
#[derive(Debug)]
pub struct AccessPointPermissions<'id> {
    pub start: Permission<'id, kind::Start>,
    pub stop: Permission<'id, kind::Stop>,
    pub remove: Permission<'id, kind::Remove>,
}

/// A command that was not taken: it comes back, and nothing changed.
#[must_use = "the refused command holds its permission"]
#[derive(Debug)]
pub struct AccessPointRefused<'id> {
    pub ask: AccessPointAsked<'id>,
    pub why: AccessPointRefusal,
}

/// Why it was not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessPointRefusal {
    /// The network runs already.
    Serves,
    /// The controller shuts down.
    ShutsDown,
}

/// Why an attempt failed, or a network that ran is over.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessPointFailure {
    /// The radio did not start.
    Radio(Unreached),
    /// The radio failed so often that it is off; the last time so. The next Start makes its whole start.
    RadioOff(RadioFailure),
    /// The radio's run ended by itself.
    RunOver,
    /// The engine did not start the network.
    Engine(BssNotStarted),
    /// The machine did not take the start.
    NotTaken(ApStartRefused),
}

/// What a Start came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Started {
    /// The network runs on this channel.
    Serves(Channel),
    /// The policy has no attempt left; the last one ended so.
    GivenUp(AccessPointFailure),
    /// Another command took its place.
    Replaced,
}

/// What the application is told of an access point.
#[must_use = "an end holds a permission"]
#[derive(Debug)]
pub enum AccessPointTold<'id, const CLIENTS: usize> {
    /// Its Start ended.
    Started(Permission<'id, kind::Start>, Started),
    /// Its Stop ended: no network runs.
    Stopped(Permission<'id, kind::Stop>),
    /// Its Remove was taken, and came to this.
    Removed(Permission<'id, kind::Remove>, Removed),
    /// The network runs again, on this channel.
    Serves(Channel),
    /// The network is over, and the policy makes another from then on.
    Interrupted {
        why: AccessPointFailure,
        again: Instant,
    },
    /// The network stops for the station beside it, and comes back with that one's link or without it.
    GivesWay,
    /// The network is given up, and no command waited for it.
    Down { why: AccessPointFailure },
    /// A client is authorized.
    Joined {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        /// How its link is protected.
        security: LinkSecurity,
    },
    /// An associated client left.
    Left {
        client: Index<CLIENTS>,
        address: IndividualAddress,
        cause: ApLeaveCause,
    },
}

/// What came for the access point.
pub enum AccessPointUnit<'u, M> {
    /// A frame, with what the port says of it.
    Frame { frame: &'u [u8], meta: M },
    /// Data of an address without a link: a client that does not know that it is none.
    Stranger(IndividualAddress),
}

/// A command to the engine, by its lane.
#[must_use = "give it to its lane"]
pub enum AccessPointOrder<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    Bss(BssCommand<BssTicket<T>, T::Block, K, CLIENTS>),
    Client(ClientCommand<ClientTicket<T>, CLIENTS>),
    Query(QueryCommand<QueryTicket<T>, CLIENTS>),
    Watch(WatchCommand<WatchTicket<T>, CLIENTS>),
}

/// The end of one.
#[must_use = "an end holds its ticket"]
pub enum AccessPointEnded<T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    Bss(BssEnd<BssTicket<T>, T::Block, K>),
    Client(ClientEnd<ClientTicket<T>, CLIENTS>),
    Query(QueryEnd<QueryTicket<T>, CLIENTS>),
    Watch(WatchEnd<WatchTicket<T>, CLIENTS>),
}

/// Whether the station beside it is at an attempt, for which the radio was asked to run: that one's failure is
/// no attempt of a network that was not to run yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Beside {
    /// It is, or is about to be.
    Attempts,
    /// It is not, or there is none.
    Rests,
}

/// Where the network stands, by the arbiter's word and the machine's.
enum Stands<C> {
    /// The arbiter knows of no wish, and the machine is idle.
    Idle,
    /// The arbiter knows that the network is wanted, and says when it starts.
    Awaits,
    /// It said so, and where.
    Starts(C),
    /// The machine starts it there.
    Comes(C),
    Serves,
    /// It is wanted no more, and the arbiter says next that it stops.
    Leaves,
    /// The machine stops it, and then this.
    Stops(Behind<C>),
}

/// What is behind a stop.
enum Behind<C> {
    Nothing,
    /// It gave way: the arbiter says when it starts again.
    Awaits,
    /// It said so already.
    Starts(C),
}

/// The switch that the arbiter ordered last.
enum Switch<C> {
    Nothing,
    /// The clients are to be told of it.
    Asked(C),
    /// They were.
    Told(C, Announced),
    /// The radio goes there with the network.
    Goes(C),
}

/// The machine from one run of the radio to the next.
enum Life<'p, T: AccessPointTypes, K: 'static, const CLIENTS: usize> {
    /// It serves the present run, or is ready for the next one.
    Lives,
    /// The last run is over.
    Ends,
    /// It begins no more.
    Gone(Occupied<'p, AccessPointPermits<T, K, CLIENTS>>),
}

/// What failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Was {
    Attempt,
    /// A network that ran.
    Network,
}

/// What is told next beside the ends of commands.
enum Owes {
    Nothing,
    Tells(News),
}

enum News {
    Serves(Channel),
    Interrupted {
        why: AccessPointFailure,
        again: Instant,
    },
    GivesWay,
    Down {
        why: AccessPointFailure,
    },
}

/// What an access point's side is made of.
pub struct AccessPointParts<
    'r,
    'p,
    T: AccessPointTypes,
    K: 'static,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> {
    pub machine: Occupied<'r, AccessPoint<'r, 'p, T, K, CLIENTS, EXCHANGES>>,
    pub policy: AccessPointPolicy<K>,
}

/// A radio with an access point alone, whose frames have the metadata `M`, over the arbiter's component
/// `Path`.
pub struct AccessPointAlone<
    'r,
    'p,
    'id,
    T: AccessPointTypes,
    K: 'static,
    M,
    Path,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> {
    machine: Occupied<'r, AccessPoint<'r, 'p, T, K, CLIENTS, EXCHANGES>>,
    side: Side<'id, K, CLIENTS>,
    life: Life<'p, T, K, CLIENTS>,
    of: PhantomData<fn() -> (M, Path)>,
}

/// What the controller holds of an access point beside its machine.
struct Side<'id, K: 'static, const CLIENTS: usize> {
    policy: AccessPointPolicy<K>,
    wish: Wish<ApProfile<CLIENTS>>,
    stands: Stands<BssChannel<K>>,
    switch: Switch<BssChannel<K>>,
    start: Asked<'id, kind::Start, Started>,
    stop: Asked<'id, kind::Stop, ()>,
    remove: Asked<'id, kind::Remove, Removed>,
    owes: Owes,
}

impl<'id, K: Ieee80211Capabilities, const CLIENTS: usize> Side<'id, K, CLIENTS> {
    fn out(&mut self) -> Stands<BssChannel<K>> {
        core::mem::replace(&mut self.stands, Stands::Idle)
    }

    /// An attempt failed, or the network that ran is over.
    fn failed(&mut self, now: Instant, on: On, why: AccessPointFailure, was: Was) {
        match self.wish.failed(now, on, self.policy.retry, None) {
            Failed::Again(again) if was == Was::Network => {
                self.owes = Owes::Tells(News::Interrupted { why, again });
            }
            Failed::Again(_) | Failed::Counted => {}
            Failed::GivenUp => self.given_up(why),
        }
    }

    /// Nobody wants the network any more, and that is told: as the end of a Start that waits, or by itself.
    fn given_up(&mut self, why: AccessPointFailure) {
        if self.start.awaits() {
            self.start.ends(Started::GivenUp(why));
        } else {
            self.owes = Owes::Tells(News::Down { why });
        }
    }

    /// Whatever is told next.
    fn tells(&mut self) -> Option<AccessPointTold<'id, CLIENTS>> {
        if let Some((permission, end)) = self.start.told() {
            return Some(AccessPointTold::Started(permission, end));
        }
        if let Some((permission, ())) = self.stop.told() {
            return Some(AccessPointTold::Stopped(permission));
        }
        if let Some((permission, end)) = self.remove.told() {
            return Some(AccessPointTold::Removed(permission, end));
        }
        match core::mem::replace(&mut self.owes, Owes::Nothing) {
            Owes::Nothing => None,
            Owes::Tells(News::Serves(on)) => Some(AccessPointTold::Serves(on)),
            Owes::Tells(News::Interrupted { why, again }) => {
                Some(AccessPointTold::Interrupted { why, again })
            }
            Owes::Tells(News::GivesWay) => Some(AccessPointTold::GivesWay),
            Owes::Tells(News::Down { why }) => Some(AccessPointTold::Down { why }),
        }
    }

    /// What the machine said: it is told on, or changes where the network stands.
    fn noticed<Path: PoolPath>(
        &mut self,
        now: Instant,
        on: On,
        notice: ApNotice<CLIENTS>,
        arbiter: &mut Arbiter<'id, BssChannel<K>, Path>,
    ) -> Option<AccessPointTold<'id, CLIENTS>> {
        match notice {
            ApNotice::Started { zero } => self.started(now, zero, arbiter),
            ApNotice::NotStarted(why) => {
                let fails = matches!(self.stands, Stands::Comes(_));
                self.stopped(arbiter);
                if fails {
                    let why = AccessPointFailure::Engine(why);
                    self.failed(now, on, why, Was::Attempt);
                }
            }
            ApNotice::Stopped => self.stopped(arbiter),
            ApNotice::Switches(Switches::At(announced)) => {
                // One that another took the place of is told of no more.
                if let Switch::Asked(target) = self.switch
                    && target.says() == announced.target()
                {
                    self.switch = Switch::Told(target, announced);
                    let at = announced.begins();
                    arbiter.access_point(AccessPointFact::Switches { target, at });
                }
            }
            ApNotice::Switches(Switches::TooLate) => {
                arbiter.access_point(AccessPointFact::TooLate);
            }
            // Its stop says so.
            ApNotice::Switches(Switches::Stopped) => {}
            ApNotice::Joined {
                client,
                address,
                security,
            } => {
                return Some(AccessPointTold::Joined {
                    client,
                    address,
                    security,
                });
            }
            ApNotice::Left {
                client,
                address,
                cause,
            } => {
                return Some(AccessPointTold::Left {
                    client,
                    address,
                    cause,
                });
            }
        }
        None
    }

    /// The network is up, its target times an interval from each other behind `zero`.
    fn started<Path: PoolPath>(
        &mut self,
        now: Instant,
        zero: Instant,
        arbiter: &mut Arbiter<'id, BssChannel<K>, Path>,
    ) {
        let on = match self.out() {
            Stands::Comes(on) => on,
            other => {
                self.stands = other;
                return;
            }
        };
        self.stands = Stands::Serves;
        self.wish.runs();
        let interval = arbiter.beacon_interval();
        let behind = interval.covering(now.saturating_duration_since(zero));
        let next_tbtt = zero.saturating_add(interval.span().saturating_mul(behind));
        arbiter.access_point(AccessPointFact::Running { next_tbtt });
        let on = on.channel();
        if self.start.awaits() {
            self.start.ends(Started::Serves(on));
        } else {
            self.owes = Owes::Tells(News::Serves(on));
        }
    }

    /// No run of the network is left at the machine.
    fn stopped<Path: PoolPath>(&mut self, arbiter: &mut Arbiter<'id, BssChannel<K>, Path>) {
        self.switch = Switch::Nothing;
        self.stands = match self.out() {
            // The arbiter counts on that start: it was told no stop between the two.
            Stands::Stops(Behind::Starts(on)) => {
                self.stands = Stands::Starts(on);
                return;
            }
            Stands::Stops(Behind::Awaits) => Stands::Awaits,
            Stands::Idle
            | Stands::Awaits
            | Stands::Starts(_)
            | Stands::Comes(_)
            | Stands::Serves
            | Stands::Leaves
            | Stands::Stops(Behind::Nothing) => Stands::Idle,
        };
        arbiter.access_point(AccessPointFact::Stopped);
    }
}

impl<
    'r,
    'p,
    'id,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    M: SignalMetadata,
    Path: PoolPath,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> AccessPointAlone<'r, 'p, 'id, T, K, M, Path, CLIENTS, EXCHANGES>
{
    /// Say to the arbiter what the wish needs now, and start what it said to. Whether anything changed.
    fn asks<R: RandomSource>(
        &mut self,
        now: Instant,
        on: On,
        arbiter: &mut Arbiter<'id, BssChannel<K>, Path>,
        random: &mut R,
    ) -> bool {
        let side = &mut self.side;
        if side.stop.awaits() && matches!(side.stands, Stands::Idle) {
            side.stop.ends(());
            return true;
        }
        if on != On::Runs {
            return false;
        }
        let (stands, changed) = match (side.out(), &side.wish) {
            (Stands::Idle, Wish::Up { at: Tries::Now, .. }) => {
                arbiter.want_access_point(now, side.policy.on);
                (Stands::Awaits, true)
            }
            (Stands::Awaits, Wish::Down) => {
                arbiter.unwant_access_point();
                (Stands::Idle, true)
            }
            // The machine knows nothing of it yet.
            (Stands::Starts(_), Wish::Down) => {
                arbiter.unwant_access_point();
                arbiter.access_point(AccessPointFact::Stopped);
                (Stands::Idle, true)
            }
            (Stands::Comes(_) | Stands::Serves, Wish::Down) => {
                arbiter.unwant_access_point();
                (Stands::Leaves, true)
            }
            (Stands::Stops(Behind::Awaits | Behind::Starts(_)), Wish::Down) => {
                arbiter.unwant_access_point();
                (Stands::Stops(Behind::Nothing), true)
            }
            (Stands::Starts(to), Wish::Up { network, .. }) => {
                let interval = arbiter.beacon_interval();
                match self.machine.start(network, to, interval, random) {
                    Ok(()) => (Stands::Comes(to), true),
                    Err(why) => {
                        arbiter.access_point(AccessPointFact::Stopped);
                        side.failed(now, on, AccessPointFailure::NotTaken(why), Was::Attempt);
                        (Stands::Idle, true)
                    }
                }
            }
            (stands, Wish::Up { .. } | Wish::Down) => (stands, false),
        };
        side.stands = stands;
        changed
    }

    /// The arbiter's command to the network.
    pub(crate) fn commanded(
        &mut self,
        command: AccessPointCommand<BssChannel<K>>,
        arbiter: &mut Arbiter<'id, BssChannel<K>, Path>,
    ) {
        self.side.stands = match (command, self.side.out()) {
            (AccessPointCommand::Start(on), Stands::Awaits) => Stands::Starts(on),
            (AccessPointCommand::Start(on), Stands::Stops(Behind::Awaits | Behind::Starts(_))) => {
                Stands::Stops(Behind::Starts(on))
            }
            (AccessPointCommand::Stop, Stands::Starts(_)) => {
                arbiter.access_point(AccessPointFact::Stopped);
                Stands::Awaits
            }
            (AccessPointCommand::Stop, stands @ (Stands::Comes(_) | Stands::Serves)) => {
                if let Stands::Serves = stands {
                    self.side.owes = Owes::Tells(News::GivesWay);
                }
                self.stops(Behind::Awaits)
            }
            (AccessPointCommand::Stop, Stands::Leaves) => self.stops(Behind::Nothing),
            (AccessPointCommand::Stop, Stands::Stops(Behind::Starts(_))) => {
                Stands::Stops(Behind::Awaits)
            }
            (AccessPointCommand::Switch { target, mode, at }, stands) => {
                match self.machine.switch(target, mode, at) {
                    Ok(()) => self.side.switch = Switch::Asked(target),
                    Err(ApNotServing) => arbiter.access_point(AccessPointFact::TooLate),
                }
                stands
            }
            // It is of a wish that is over.
            (AccessPointCommand::Start(_) | AccessPointCommand::Stop, stands) => stands,
        };
    }

    /// The machine has a run of the network, which goes, and then `behind`. One whose start was refused says so
    /// by itself, and that is its stop's end.
    fn stops(&mut self, behind: Behind<BssChannel<K>>) -> Stands<BssChannel<K>> {
        match self.machine.stop() {
            Ok(()) | Err(ApNotServing) => Stands::Stops(behind),
        }
    }

    /// Where the radio is to go with the network: as its clients were told.
    pub(crate) fn moves(
        &mut self,
        to: BssChannel<K>,
        at: Instant,
    ) -> Arbitrated<PortChannel<BssChannel<K>>> {
        match self.side.switch {
            Switch::Told(_, announced) if announced.begins() == at => {
                // The network rests on its old channel from then on, so it goes however late.
                let not_after = Instant::from_micros(u64::MAX);
                let go = BssMove::new(announced, not_after, |_| {
                    Ok::<_, Infallible>(to.supported())
                });
                self.side.switch = Switch::Goes(to);
                match go {
                    Ok(go) => Arbitrated::Moves(Move::Bss(go)),
                }
            }
            Switch::Told(..) | Switch::Asked(_) | Switch::Goes(_) | Switch::Nothing => {
                Arbitrated::StaysHere
            }
        }
    }
}

impl<
    'r,
    'p,
    'id,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    M: SignalMetadata,
    Path: PoolPath,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> AccessPointAlone<'r, 'p, 'id, T, K, M, Path, CLIENTS, EXCHANGES>
{
    /// The radio did not start for the roles.
    pub(crate) fn radio_failed(
        &mut self,
        now: Instant,
        on: On,
        why: AccessPointFailure,
        beside: Beside,
    ) {
        // It was the station's attempt: the network was not to run yet.
        if beside == Beside::Attempts && matches!(self.side.stands, Stands::Idle) {
            return;
        }
        let was = match self.side.stands {
            Stands::Serves => Was::Network,
            Stands::Idle
            | Stands::Awaits
            | Stands::Starts(_)
            | Stands::Comes(_)
            | Stands::Leaves
            | Stands::Stops(_) => Was::Attempt,
        };
        self.side.failed(now, on, why, was);
    }

    /// [`Roles::run_over`].
    pub(crate) fn is_over(&mut self, now: Instant, on: On, by: ArbiterEnd, beside: Beside) {
        if by == ArbiterEnd::PortFailed {
            self.radio_failed(now, on, AccessPointFailure::RunOver, beside);
        }
        self.life = Life::Ends;
        self.side.switch = Switch::Nothing;
        self.side.stands = match self.side.out() {
            Stands::Idle | Stands::Awaits | Stands::Starts(_) => Stands::Idle,
            Stands::Comes(_) | Stands::Serves | Stands::Leaves | Stands::Stops(_) => {
                self.machine.finish();
                Stands::Stops(Behind::Nothing)
            }
        };
    }

    /// [`Roles::step`], which knows of no station.
    pub(crate) fn steps<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        on: On,
        arbiter: &mut Arbiter<'id, BssChannel<K>, Path>,
        lent: Lent<'_, E, R>,
    ) -> StepOf<'_, 'id, T, K, CLIENTS> {
        if let Some(told) = self.side.tells() {
            return Step::Tells(told);
        }
        let Lent { engines, random } = lent;
        if self.asks(now, on, arbiter, random) {
            return Step::Again;
        }
        let Self { machine, side, .. } = self;
        let notice = match machine.poll_action(now, ApLent { engines, random }) {
            None => return Step::Rests,
            Some(ApAction::Bss(command)) => {
                return Step::Orders(AccessPointOrder::Bss(command));
            }
            Some(ApAction::Client(command)) => {
                return Step::Orders(AccessPointOrder::Client(command));
            }
            Some(ApAction::Query(command)) => {
                return Step::Orders(AccessPointOrder::Query(command));
            }
            Some(ApAction::Watch(command)) => {
                return Step::Orders(AccessPointOrder::Watch(command));
            }
            // The client's facts go to the engine with its link.
            Some(ApAction::Associated { .. }) => return Step::Again,
            Some(ApAction::Compute(operation, right)) => {
                return Step::Computes((operation, right));
            }
            Some(ApAction::Notify(notice)) => notice,
        };
        match side.noticed(now, on, notice, arbiter) {
            Some(told) => Step::Tells(told),
            None => Step::Again,
        }
    }
}

/// What the curve engine is asked by an access point, with the right to ask it.
type Asks<'a, T> = (
    Operation<'a, ResponderAsker>,
    <T as AccessPointTypes>::Curve,
);
/// A step of an access point's.
type StepOf<'a, 'id, T, K, const CLIENTS: usize> =
    Step<AccessPointOrder<T, K, CLIENTS>, AccessPointTold<'id, CLIENTS>, Asks<'a, T>>;

impl<T: AccessPointTypes, K, M, Path, const CLIENTS: usize, const EXCHANGES: usize> Sealed
    for AccessPointAlone<'_, '_, '_, T, K, M, Path, CLIENTS, EXCHANGES>
{
}

impl<
    'r,
    'p,
    'id,
    T: AccessPointTypes,
    K: Ieee80211Capabilities,
    M: SignalMetadata,
    Path: PoolPath,
    const CLIENTS: usize,
    const EXCHANGES: usize,
> Roles<'id> for AccessPointAlone<'r, 'p, 'id, T, K, M, Path, CLIENTS, EXCHANGES>
{
    type Parts = AccessPointParts<'r, 'p, T, K, CLIENTS, EXCHANGES>;
    type Channel = BssChannel<K>;
    type ArbiterPath = Path;
    type Ask<'a> = AccessPointAsk<'a, 'id, CLIENTS>;
    type Refused = AccessPointRefused<'id>;
    type Permissions = AccessPointPermissions<'id>;
    type Told = AccessPointTold<'id, CLIENTS>;
    type Order = AccessPointOrder<T, K, CLIENTS>;
    type Ended = AccessPointEnded<T, K, CLIENTS>;
    type Unit<'u> = AccessPointUnit<'u, M>;
    type Dropped<S> = ApDrop;
    type Operation<'a>
        = Asks<'a, T>
    where
        Self: 'a;
    type Completion = (Completion<ResponderAsker>, T::Curve);
    /// What its machine drops it answers to who gave it, and it has nothing else to say.
    type Event = Infallible;
    type Permits = Occupied<'p, AccessPointPermits<T, K, CLIENTS>>;

    fn of(parts: Self::Parts) -> Self {
        let AccessPointParts { machine, policy } = parts;
        Self {
            machine,
            side: Side {
                policy,
                wish: Wish::Down,
                stands: Stands::Idle,
                switch: Switch::Nothing,
                start: Asked::Nothing,
                stop: Asked::Nothing,
                remove: Asked::Nothing,
                owes: Owes::Nothing,
            },
            life: Life::Lives,
            of: PhantomData,
        }
    }

    fn permissions(&self) -> AccessPointPermissions<'id> {
        AccessPointPermissions {
            start: Permission::new(),
            stop: Permission::new(),
            remove: Permission::new(),
        }
    }

    fn command(&mut self, ask: Self::Ask<'_>, life: Stays) -> Result<(), AccessPointRefused<'id>> {
        let serves = matches!(self.side.stands, Stands::Serves) && !self.side.wish.is_down();
        let why = match &ask {
            _ if life == Stays::ShutsDown => Some(AccessPointRefusal::ShutsDown),
            AccessPointAsk::Start(..) if serves => Some(AccessPointRefusal::Serves),
            AccessPointAsk::Start(..) | AccessPointAsk::Stop(_) | AccessPointAsk::Remove(..) => {
                None
            }
        };
        if let Some(why) = why {
            let ask = match ask {
                AccessPointAsk::Start(permission, _) => AccessPointAsked::Start(permission),
                AccessPointAsk::Stop(permission) => AccessPointAsked::Stop(permission),
                AccessPointAsk::Remove(permission, _) => AccessPointAsked::Remove(permission),
            };
            return Err(AccessPointRefused { ask, why });
        }
        match ask {
            AccessPointAsk::Start(permission, network) => {
                self.side.start.asks(permission);
                self.side.wish = Wish::up(network.duplicate());
            }
            AccessPointAsk::Stop(permission) => {
                self.side.stop.asks(permission);
                self.goes_down();
            }
            AccessPointAsk::Remove(permission, client) => {
                self.side.remove.asks(permission);
                self.side.remove.ends(match self.machine.remove(client) {
                    Ok(()) => Removed::Leaves,
                    Err(ApNotServing) => Removed::NotThere,
                });
            }
        }
        Ok(())
    }

    fn goes_down(&mut self) {
        self.side.start.ends(Started::Replaced);
        self.side.wish = Wish::Down;
    }

    fn ended(&mut self, now: Instant, ended: Self::Ended, _: &mut impl EventSink<Infallible>) {
        match ended {
            AccessPointEnded::Bss(end) => self.machine.bss_ended(end, now),
            AccessPointEnded::Client(end) => self.machine.client_ended(end, now),
            AccessPointEnded::Query(end) => self.machine.query_ended(end, now),
            AccessPointEnded::Watch(end) => self.machine.watch_ended(end, now),
        }
    }

    fn arbitrated(
        &mut self,
        _: Instant,
        action: ArbiterAction<'id, BssChannel<K>, Path>,
        arbiter: &mut Arbiter<'id, BssChannel<K>, Path>,
        _: &mut impl EventSink<Infallible>,
    ) -> Arbitrated<PortChannel<BssChannel<K>>> {
        match action {
            ArbiterAction::AccessPoint(command) => {
                self.commanded(command, arbiter);
                Arbitrated::Taken
            }
            // There is no station: it is told nothing, and nothing goes away for it.
            ArbiterAction::Station(_) => Arbitrated::Taken,
            ArbiterAction::Move(
                MoveOrder::Absence { .. } | MoveOrder::Widens { .. } | MoveOrder::Sleep { .. },
            ) => Arbitrated::StaysHere,
            ArbiterAction::Move(MoveOrder::Bss { to, at }) => self.moves(to, at),
            ArbiterAction::Move(MoveOrder::Home { to, from }) => Arbitrated::Moves(stays(to, from)),
        }
    }

    fn receive<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        unit: AccessPointUnit<'_, M>,
        lent: Lent<'_, E, R>,
        _: &mut impl EventSink<Infallible>,
    ) -> Result<(), ApDrop> {
        let Lent { engines, random } = lent;
        let received = match unit {
            AccessPointUnit::Frame { frame, meta } => {
                let evidence = (Integrity::of(meta.common().crypto), meta.link_metric());
                self.machine
                    .receive(now, frame, evidence, ApLent { engines, random })
            }
            AccessPointUnit::Stranger(address) => self.machine.stranger(now, address),
        };
        match received {
            ApReceived::Taken => Ok(()),
            ApReceived::Dropped(why) => Err(why),
        }
    }

    fn computed<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        completion: Self::Completion,
        lent: Lent<'_, E, R>,
        _: &mut impl EventSink<Infallible>,
    ) {
        let Lent { engines, random } = lent;
        self.machine
            .computed(completion, now, ApLent { engines, random });
    }

    fn due(&mut self, now: Instant, _: &mut impl EventSink<Infallible>) {
        // The machine looks at its own times in each step.
        self.side.wish.is_due(now);
    }

    fn deadline(&self) -> Option<Instant> {
        [self.side.wish.deadline(), self.machine.poll_deadline()]
            .into_iter()
            .flatten()
            .min()
    }

    fn moved(&mut self, done: MoveDone) {
        let Switch::Goes(to) = self.side.switch else {
            return;
        };
        self.side.switch = Switch::Nothing;
        // A network that is to stop says that instead.
        if let (MoveDone::Moved, Stands::Serves) = (done, &self.side.stands) {
            self.side.owes = Owes::Tells(News::Serves(to.channel()));
        }
    }

    fn not_started(&mut self, now: Instant, on: On, why: Unreached) {
        self.radio_failed(now, on, AccessPointFailure::Radio(why), Beside::Rests);
    }

    fn radio_off(&mut self, why: RadioFailure) {
        if self.side.wish.is_down() {
            return;
        }
        self.side.wish = Wish::Down;
        self.side.given_up(AccessPointFailure::RadioOff(why));
    }

    fn run_over(
        &mut self,
        now: Instant,
        on: On,
        by: ArbiterEnd,
        _: &mut Arbiter<'id, BssChannel<K>, Path>,
    ) {
        self.is_over(now, on, by, Beside::Rests);
    }

    fn wants(&self) -> Wants<BssChannel<K>> {
        match (&self.side.stands, &self.side.wish, &self.life) {
            (Stands::Idle, Wish::Up { at: Tries::Now, .. }, _) => Wants::Run(self.side.policy.on),
            (Stands::Idle, Wish::Down, Life::Lives) => Wants::Nothing,
            (Stands::Idle, Wish::Down, Life::Gone(_)) => Wants::Gone(AllHome(())),
            // It pauses, or the present run serves it.
            (Stands::Idle, Wish::Up { .. }, _)
            | (
                Stands::Awaits
                | Stands::Starts(_)
                | Stands::Comes(_)
                | Stands::Serves
                | Stands::Stops(_),
                Wish::Up { .. },
                Life::Lives,
            ) => Wants::Enough,
            (
                Stands::Idle
                | Stands::Awaits
                | Stands::Starts(_)
                | Stands::Comes(_)
                | Stands::Serves
                | Stands::Leaves
                | Stands::Stops(_),
                Wish::Down | Wish::Up { .. },
                Life::Lives | Life::Ends | Life::Gone(_),
            ) => Wants::Out,
        }
    }

    fn step<E: Engines, R: RandomSource>(
        &mut self,
        now: Instant,
        on: On,
        arbiter: &mut Arbiter<'id, BssChannel<K>, Path>,
        lent: Lent<'_, E, R>,
        _: &mut impl EventSink<Infallible>,
    ) -> Step<Self::Order, Self::Told, Self::Operation<'_>> {
        self.steps(now, on, arbiter, lent)
    }

    fn begins_anew(&mut self) {
        // Its machine keeps its permits from one run to the next, and is ready once its stop ended: no run is
        // asked with that out.
        if let (Life::Ends, Stands::Idle) = (&self.life, &self.side.stands) {
            self.life = Life::Lives;
        }
    }

    fn begins_no_more(&mut self) {
        if let Life::Ends = self.life
            && self.side.wish.is_down()
            && let Stands::Idle = self.side.stands
            && let Some(permits) = self.machine.give()
        {
            self.life = Life::Gone(permits);
        }
    }

    fn gives(&mut self) -> Option<Self::Permits> {
        match core::mem::replace(&mut self.life, Life::Ends) {
            Life::Gone(left) => Some(left),
            other @ (Life::Lives | Life::Ends) => {
                self.life = other;
                None
            }
        }
    }
}
