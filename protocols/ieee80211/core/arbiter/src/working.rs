//! The arbiter of a radio that runs: the port's channel, the one move that is out, the move that the
//! pair owes, and the station's two leases with what each came to.

use core::mem;
use core::num::NonZeroU64;

use oer_portable_time_values::{Duration, Instant, NonZeroDomainDuration};
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;
use oer_protocols_radio_contracts_installation::PoolPath;

use crate::coordinator::{
    ApFollowPolicy, ApSchedule, ChannelCoordinator, CoordinatorAction, JoinAway,
};
use crate::{
    AbsencePlace, AccessPointCommand, AccessPointFact, ArbiterPolicy, CancelReason, InTheWay,
    LeaseId, LeasePlace, LeaveReason, MoveDone, MoveOrder, Refusal, SleepEnd, StationNotice,
    UpstreamFact, Visit,
};

/// What the access point is owed: one command, or its stop with the start behind it.
pub(super) enum ToAccessPoint<C> {
    Nothing,
    Stop,
    Restart(C),
    Start(C),
    Announce(AccessPointCommand<C>),
}

impl<C> ToAccessPoint<C> {
    pub(super) fn next(&mut self) -> Option<AccessPointCommand<C>> {
        let (rest, command) = match mem::replace(self, Self::Nothing) {
            Self::Nothing => return None,
            Self::Stop => (Self::Nothing, AccessPointCommand::Stop),
            Self::Restart(channel) => (Self::Start(channel), AccessPointCommand::Stop),
            Self::Start(channel) => (Self::Nothing, AccessPointCommand::Start(channel)),
            Self::Announce(command) => (Self::Nothing, command),
        };
        *self = rest;
        Some(command)
    }

    /// Whether its next command is a start.
    pub(super) const fn starts_next(&self) -> bool {
        matches!(self, Self::Start(_))
    }

    /// It is to stop: a start that it was not told of yet is taken back.
    fn stops(&mut self) {
        *self = match self {
            Self::Start(_) => Self::Nothing,
            Self::Nothing | Self::Stop | Self::Restart(_) | Self::Announce(_) => Self::Stop,
        };
    }

    fn starts(&mut self, channel: C) {
        *self = match self {
            Self::Stop | Self::Restart(_) => Self::Restart(channel),
            Self::Nothing | Self::Start(_) | Self::Announce(_) => Self::Start(channel),
        };
    }
}

/// Whether the station is to be told to leave.
enum ToLeave {
    No,
    Yes(LeaveReason),
}

/// What is owed beside the leases' own notices.
pub(super) struct Owed<C> {
    pub(super) access_point: ToAccessPoint<C>,
    leave: ToLeave,
}

impl<C> Owed<C> {
    pub(super) const fn nothing() -> Self {
        Self {
            access_point: ToAccessPoint::Nothing,
            leave: ToLeave::No,
        }
    }

    /// The station is to leave. The run's own end is the reason above every other.
    pub(super) const fn leave(&mut self, reason: LeaveReason) {
        if !matches!(self.leave, ToLeave::Yes(LeaveReason::PortFailed)) {
            self.leave = ToLeave::Yes(reason);
        }
    }

    pub(super) const fn leaves<'id, Path: PoolPath>(
        &mut self,
    ) -> Option<StationNotice<'id, C, Path>> {
        match mem::replace(&mut self.leave, ToLeave::No) {
            ToLeave::No => None,
            ToLeave::Yes(reason) => Some(StationNotice::Leave(reason)),
        }
    }
}

/// Whether the station was told of something.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Says {
    Owed,
    Told,
}

impl Says {
    /// Whether it is told now.
    fn now(&mut self) -> bool {
        mem::replace(self, Self::Told) == Self::Owed
    }
}

/// As what a lease ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum EndsAs {
    Ended,
    Cancelled(CancelReason),
}

/// The times of an absence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Span {
    from: Instant,
    /// The last instant at which it may begin.
    latest: Instant,
    /// When the way home begins.
    back: Instant,
    /// When the port is home.
    until: Instant,
}

impl Span {
    /// Of `length` from `from` on, which has room for both ways, the shortest listening and a lead.
    fn new(from: Instant, length: Duration, policy: &ArbiterPolicy) -> Self {
        let until = from.saturating_add(length);
        let back = before(until, policy.way());
        let latest = before(back, policy.min_listen.saturating_add(policy.way()));
        Self {
            from,
            latest,
            back,
            until,
        }
    }

    pub(super) const fn absence<'id, Path: PoolPath>(
        &self,
        id: LeaseId<'id, Path>,
    ) -> crate::Absence<'id, Path> {
        crate::Absence {
            id,
            from: self.from,
            until: self.until,
            back: self.back,
        }
    }

    fn order<C>(&self, to: C) -> MoveOrder<C> {
        MoveOrder::Absence {
            to,
            from: self.from,
            latest: self.latest,
            back: self.back,
        }
    }
}

/// How far a sleep is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SleepAt {
    /// Its move goes as soon as it is asked for: no later than `latest`, and the way back begins at `back`.
    Asked {
        from: Instant,
        latest: Instant,
        back: Instant,
    },
    Out,
}

/// How far an absence is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AwayAt {
    /// The access point of the station did not hear yet that it leaves.
    NotReady,
    Ready,
    /// Its move is ordered.
    Out(Says, EndsAs),
}

/// When a stay ends.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Ends {
    /// As it is given back.
    Never,
    /// So long behind its start.
    After(Duration),
    At(Instant),
    /// It was given back: as soon as the absence from it is over.
    Now,
}

/// Whether the access point moved for a join that did not connect yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Followed {
    No,
    Yes,
}

/// Whether a move of the access point's for a join came to nothing with the lease.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use = "a follow that failed is to be told to the coordinator"]
pub(super) enum FollowEnds {
    None,
    Failed,
}

/// How far a primary lease is.
pub(super) enum PrimaryAt {
    /// A stay, before its start.
    Waits { from: Instant, ends: Ends },
    /// A stay that starts with the access point's announced move.
    Follows { from: Instant, deadline: Instant },
    /// A stay, whose move is ordered.
    Goes {
        ends: Ends,
        /// `Ended` for one that nobody cancelled meanwhile.
        cancelled: EndsAs,
    },
    /// A stay: the port is there.
    Runs {
        ends: Ends,
        followed: Followed,
        started: Says,
        moved: Says,
    },
    /// An absence beside the access point.
    Away(Span, AwayAt),
}

impl PrimaryAt {
    const fn follow_ends(&self) -> FollowEnds {
        match self {
            Self::Follows { .. }
            | Self::Runs {
                followed: Followed::Yes,
                ..
            } => FollowEnds::Failed,
            Self::Waits { .. } | Self::Goes { .. } | Self::Runs { .. } | Self::Away(..) => {
                FollowEnds::None
            }
        }
    }
}

/// The station's primary lease.
pub(super) enum Primary<'id, C, Path: PoolPath> {
    /// The place is the station's.
    Free,
    Leased(LeaseId<'id, Path>, C, LeasePlace<'id, Path>, PrimaryAt),
    /// The station is to have its place back.
    Ended(EndsAs, LeasePlace<'id, Path>),
}

/// The connected station's absence, or its radio's sleep: it has one place for both.
pub(super) enum Absence<'id, C, Path: PoolPath> {
    Free,
    Leased(LeaseId<'id, Path>, C, AbsencePlace<'id, Path>, Span, AwayAt),
    Ended(EndsAs, AbsencePlace<'id, Path>),
    Sleeps(AbsencePlace<'id, Path>, SleepAt),
    Woke(SleepEnd, AbsencePlace<'id, Path>),
}

impl<C, Path: PoolPath> Absence<'_, C, Path> {
    /// Whether the station has one: nothing else is asked of the radio before its end.
    const fn is_leased(&self) -> bool {
        matches!(self, Self::Leased(..) | Self::Sleeps(..))
    }
}

/// Both.
pub(super) struct Leases<'id, C, Path: PoolPath> {
    pub(super) primary: Primary<'id, C, Path>,
    pub(super) absence: Absence<'id, C, Path>,
}

impl<'id, C: InstanceChannel, Path: PoolPath> Leases<'id, C, Path> {
    pub(super) const fn free() -> Self {
        Self {
            primary: Primary::Free,
            absence: Absence::Free,
        }
    }

    /// The primary lease ends now, however far it is.
    fn end_primary(&mut self, end: EndsAs) -> FollowEnds {
        match mem::replace(&mut self.primary, Primary::Free) {
            Primary::Leased(_, _, place, at) => {
                self.primary = Primary::Ended(end, place);
                at.follow_ends()
            }
            other @ (Primary::Free | Primary::Ended(..)) => {
                self.primary = other;
                FollowEnds::None
            }
        }
    }

    fn end_absence(&mut self, end: EndsAs) {
        self.absence = match mem::replace(&mut self.absence, Absence::Free) {
            Absence::Leased(_, _, place, ..) => Absence::Ended(end, place),
            Absence::Sleeps(place, _) => Absence::Woke(SleepEnd::NotBegun, place),
            other @ (Absence::Free | Absence::Ended(..) | Absence::Woke(..)) => other,
        };
    }

    /// The sleep that was out ended so.
    fn sleep_ends(&mut self, end: SleepEnd) {
        self.absence = match mem::replace(&mut self.absence, Absence::Free) {
            Absence::Sleeps(place, _) => Absence::Woke(end, place),
            other @ (Absence::Free
            | Absence::Leased(..)
            | Absence::Ended(..)
            | Absence::Woke(..)) => other,
        };
    }

    /// The absence is off: at once before its move, and as the port is home behind it. A sleep that is out ends by
    /// itself.
    fn cancel_absence(&mut self, reason: CancelReason) {
        match &mut self.absence {
            Absence::Leased(_, _, _, _, AwayAt::Out(_, end)) => *end = EndsAs::Cancelled(reason),
            Absence::Sleeps(_, SleepAt::Out) => {}
            Absence::Free
            | Absence::Leased(..)
            | Absence::Ended(..)
            | Absence::Sleeps(..)
            | Absence::Woke(..) => self.end_absence(EndsAs::Cancelled(reason)),
        }
    }

    pub(super) fn run_ends(&mut self, reason: CancelReason) -> FollowEnds {
        self.end_absence(EndsAs::Cancelled(reason));
        self.end_primary(EndsAs::Cancelled(reason))
    }

    /// Whether the primary lease of this name runs, for which the port remains.
    pub(super) fn runs(&self, lease: LeaseId<'id, Path>) -> bool {
        matches!(&self.primary, Primary::Leased(id, _, _, PrimaryAt::Runs { .. }) if *id == lease)
    }

    /// The absence of this name is given back. One that is out ends by its time.
    pub(super) fn stays(&mut self, lease: LeaseId<'id, Path>) {
        if let Absence::Leased(id, _, _, _, AwayAt::NotReady | AwayAt::Ready) = &self.absence
            && *id == lease
        {
            self.end_absence(EndsAs::Cancelled(CancelReason::Released));
        }
    }

    pub(super) fn release(&mut self, lease: LeaseId<'id, Path>) -> FollowEnds {
        let released = CancelReason::Released;
        match &mut self.primary {
            Primary::Leased(id, _, _, at) if *id == lease => match at {
                PrimaryAt::Waits { .. }
                | PrimaryAt::Follows { .. }
                | PrimaryAt::Away(_, AwayAt::NotReady | AwayAt::Ready) => {
                    self.end_primary(EndsAs::Cancelled(released))
                }
                PrimaryAt::Goes { cancelled, .. } => {
                    *cancelled = EndsAs::Cancelled(released);
                    FollowEnds::None
                }
                PrimaryAt::Runs { ends, .. } => {
                    *ends = Ends::Now;
                    if let Absence::Leased(_, _, _, _, AwayAt::NotReady | AwayAt::Ready) =
                        &self.absence
                    {
                        self.end_absence(EndsAs::Cancelled(released));
                    }
                    FollowEnds::None
                }
                PrimaryAt::Away(_, AwayAt::Out(..)) => FollowEnds::None,
            },
            Primary::Free | Primary::Leased(..) | Primary::Ended(..) => FollowEnds::None,
        }
    }

    /// The next notice of a lease.
    pub(super) fn notice(&mut self) -> Option<StationNotice<'id, C, Path>> {
        if let Primary::Leased(_, _, _, at) = &mut self.primary {
            let started = match at {
                PrimaryAt::Runs { started, .. } | PrimaryAt::Away(_, AwayAt::Out(started, _)) => {
                    started.now()
                }
                PrimaryAt::Waits { .. }
                | PrimaryAt::Follows { .. }
                | PrimaryAt::Goes { .. }
                | PrimaryAt::Away(_, AwayAt::NotReady | AwayAt::Ready) => false,
            };
            if started {
                return Some(StationNotice::LeaseStarted);
            }
        }
        if let Absence::Leased(_, _, _, _, AwayAt::Out(started, _)) = &mut self.absence
            && started.now()
        {
            return Some(StationNotice::AbsenceStarted);
        }
        match mem::replace(&mut self.absence, Absence::Free) {
            Absence::Ended(EndsAs::Ended, place) => {
                return Some(StationNotice::AbsenceEnded(place));
            }
            Absence::Ended(EndsAs::Cancelled(reason), place) => {
                return Some(StationNotice::AbsenceCancelled(reason, place));
            }
            Absence::Woke(end, place) => return Some(StationNotice::SleepEnded(end, place)),
            other @ (Absence::Free | Absence::Leased(..) | Absence::Sleeps(..)) => {
                self.absence = other;
            }
        }
        match mem::replace(&mut self.primary, Primary::Free) {
            Primary::Ended(EndsAs::Ended, place) => {
                return Some(StationNotice::LeaseEnded(place));
            }
            Primary::Ended(EndsAs::Cancelled(reason), place) => {
                return Some(StationNotice::LeaseCancelled(reason, place));
            }
            other @ (Primary::Free | Primary::Leased(..)) => self.primary = other,
        }
        match &mut self.primary {
            Primary::Leased(_, channel, _, PrimaryAt::Runs { moved, .. }) => {
                moved.now().then_some(StationNotice::Moved(*channel))
            }
            Primary::Free | Primary::Leased(..) | Primary::Ended(..) => None,
        }
    }
}

/// The move that is out.
enum Out<C> {
    Nothing,
    /// Of the primary lease.
    Primary,
    /// Of the station's absence.
    Absence,
    /// Of the station's sleep.
    Sleep,
    /// Of the pair, to this channel.
    Pair(C),
    /// Of the station's upstream, which widened, to this channel.
    Widens(C),
}

/// The move that the port owes the pair: the upstream's when the station is alone, or the access
/// point's.
enum Pair<C> {
    Stays,
    Moves {
        target: C,
        at: Instant,
    },
    /// The upstream widened: the port goes to this channel of its primary once nothing that was granted is in the way.
    Widens(C),
}

/// Who may be on the air of the port's channel with the station.
enum Beside {
    Nobody,
    AccessPoint,
    /// An access point that is on its way up or down: the port goes nowhere before it is told.
    Between,
}

/// Where in the beacon interval the absences beside an access point begin.
///
/// An access point's beacon comes at one phase of our interval for as long as its interval is ours
/// or a multiple, which most are. So a place of the absences that never moves hears some of them
/// never. The place moves once a round over the channels, so that each channel has every place in
/// its turn, however many channels there are.
enum Places<C> {
    /// None was asked yet.
    None,
    Round {
        /// The channel that the round began with: the next round begins as it comes again.
        first: C,
        place: u32,
        /// The absences since.
        visits: u32,
    },
}

/// More absences than any round has: the channels are others now, and `first` does not come again.
const LONGEST_ROUND: u32 = 64;

impl<C: InstanceChannel> Places<C> {
    /// The place of an absence for `channel`, the next one.
    fn next(&mut self, channel: C) -> u32 {
        let (first, place, visits) = match *self {
            Self::None => (channel, 0, 0),
            Self::Round {
                first,
                place,
                visits,
            } if channel == first || visits >= LONGEST_ROUND => (channel, place.wrapping_add(1), 0),
            Self::Round {
                first,
                place,
                visits,
            } => (first, place, visits.saturating_add(1)),
        };
        *self = Self::Round {
            first,
            place,
            visits,
        };
        place
    }
}

/// How far behind the first place that fits the one of number `place` is, of absences that listen for
/// `listens` and may begin anywhere in `room`: the places step over it by no more than what one
/// listens, so all of them together hear all of it.
fn stepped(place: u32, room: Duration, listens: Duration) -> Duration {
    let one = NonZeroU64::new(listens.as_micros()).unwrap_or(NonZeroU64::MIN);
    let steps = room.covering(NonZeroDomainDuration::from_micros(one));
    let at = u64::from(place)
        .checked_rem(steps.saturating_add(1))
        .unwrap_or(0);
    let behind = room.as_micros().saturating_mul(at);
    Duration::from_micros(behind.checked_div(steps).unwrap_or(0))
}

pub(super) struct Working<C> {
    coordinator: ChannelCoordinator<C>,
    /// Where the port stands, or comes home to.
    home: C,
    pair: Pair<C>,
    out: Out<C>,
    places: Places<C>,
}

/// `lead` before `at`, or the clock's beginning.
fn before(at: Instant, lead: Duration) -> Instant {
    at.checked_sub(lead).unwrap_or(Instant::from_micros(0))
}

impl<C: InstanceChannel> Working<C> {
    pub(super) const fn new(policy: ApFollowPolicy, channel: C) -> Self {
        Self {
            coordinator: ChannelCoordinator::new(policy),
            home: channel,
            pair: Pair::Stays,
            out: Out::Nothing,
            places: Places::None,
        }
    }

    /// Whether a move is out.
    pub(super) const fn is_out(&self) -> bool {
        !matches!(self.out, Out::Nothing)
    }

    pub(super) const fn home(&self) -> C {
        self.home
    }

    /// The channel of the access point that runs.
    pub(super) fn beside(&self) -> Option<C> {
        self.coordinator.schedule().map(|_| self.home)
    }

    const fn is_beside(&self) -> Beside {
        match self.coordinator.schedule() {
            Some(_) => Beside::AccessPoint,
            None if self.coordinator.station_is_alone() => Beside::Nobody,
            None => Beside::Between,
        }
    }

    /// The station gives its running lease back, and its link with it.
    pub(super) fn link_ends(&mut self) {
        self.coordinator.link_ended();
        self.forgets_the_upstream();
    }

    pub(super) fn follow_ends(&mut self, ends: FollowEnds) {
        if ends == FollowEnds::Failed {
            self.coordinator.follow_failed();
        }
    }

    pub(super) fn stop_access_point(&mut self, owed: &mut Owed<C>) {
        if self.coordinator.stop_access_point() {
            owed.access_point.stops();
        }
    }

    /// The times of an absence of `dwell` to `channel` from `earliest` on, and the beginning that its
    /// place is counted from: beside an access point behind one of its target times, home again before
    /// the next, alone at once.
    fn span(
        &mut self,
        earliest: Instant,
        (channel, dwell): (C, Duration),
        policy: &ArbiterPolicy,
    ) -> (Instant, Span) {
        let ways = policy.way().saturating_add(policy.way());
        let length = dwell
            .max(policy.min_listen.saturating_add(policy.lead))
            .saturating_add(ways)
            .min(policy.absence);
        let (slot, from) = match self.coordinator.schedule() {
            Some(schedule) => {
                let slot = crate::slot(&schedule, earliest, policy.guard);
                // As far from the next beacon as from the last: the policy was checked against the
                // interval, so there is room.
                let taken = length
                    .saturating_add(policy.guard)
                    .saturating_add(policy.guard);
                let room = schedule.beacon_interval.span().saturating_sub(taken);
                let place = self.places.next(channel);
                let behind = stepped(place, room, length.saturating_sub(ways));
                (slot, slot.saturating_add(behind))
            }
            None => (earliest, earliest),
        };
        (slot, Span::new(from, length, policy))
    }

    /// How a visit goes.
    pub(super) fn visits<'id, Path: PoolPath>(
        &mut self,
        now: Instant,
        id: LeaseId<'id, Path>,
        (channel, dwell): (C, Duration),
        policy: &ArbiterPolicy,
        (leases, owed): (&mut Leases<'id, C, Path>, &mut Owed<C>),
    ) -> (PrimaryAt, Visit<'id, C, Path>) {
        // An upstream that stays lost: our access point stops, and the station scans alone.
        let action = self.coordinator.upstream_rescan(now, policy.loss);
        self.apply(action, leases, owed);
        let search = self.coordinator.next_search(policy.search);
        let earliest = search.map_or(now, |next| next.max(now));
        let access_point = self.beside();
        let away = !self.home.channel().carries(channel.channel());
        let (at, slot, visit) = if away && access_point.is_some() {
            let (slot, span) = self.span(earliest, (channel, dwell), policy);
            let visit = Visit {
                id,
                back: Some(span.back),
                access_point,
            };
            (PrimaryAt::Away(span, AwayAt::Ready), slot, visit)
        } else {
            let from = earliest;
            let visit = Visit {
                id,
                back: None,
                access_point,
            };
            // The station sets its receive rule there before it listens.
            let ends = Ends::After(policy.way().saturating_add(dwell));
            (PrimaryAt::Waits { from, ends }, from, visit)
        };
        // The next one of a search is counted from the interval of this one, wherever in it this one
        // lies.
        self.coordinator.searches(slot);
        (at, visit)
    }

    /// How a join's stay goes, and from when on.
    pub(super) fn joins(
        &mut self,
        now: Instant,
        channel: C,
        owed: &mut Owed<C>,
    ) -> Result<(PrimaryAt, Instant), Refusal> {
        if !self.home.channel().carries(channel.channel())
            && let Some(schedule) = self.coordinator.schedule()
        {
            return self.joins_away(now, channel, &schedule, owed);
        }
        let ends = Ends::Never;
        Ok((PrimaryAt::Waits { from: now, ends }, now))
    }

    /// A join away from the channel of the access point that runs.
    fn joins_away(
        &mut self,
        now: Instant,
        target: C,
        schedule: &ApSchedule<C>,
        owed: &mut Owed<C>,
    ) -> Result<(PrimaryAt, Instant), Refusal> {
        match self.coordinator.station_joining_away(now) {
            JoinAway::Follow { count } => {
                let from = schedule.switch_at(now, count);
                let deadline = from.saturating_add(schedule.beacon_interval.span());
                self.coordinator.follow_announced(now);
                owed.access_point = ToAccessPoint::Announce(AccessPointCommand::Switch {
                    target,
                    mode: ChannelSwitchMode::Continue,
                    at: from,
                });
                Ok((PrimaryAt::Follows { from, deadline }, from))
            }
            JoinAway::TooSoon { retry_at } => Err(Refusal::TooSoon { retry_at }),
        }
    }

    /// The times of an absence from a stay.
    pub(super) fn absence(
        &mut self,
        now: Instant,
        listens: (C, Duration),
        policy: &ArbiterPolicy,
    ) -> Span {
        self.span(now.saturating_add(policy.preparation), listens, policy)
            .1
    }

    /// What is in the way of a sleep, whenever it would end; `None`: nothing is. A sleep that is out is in nobody's way.
    pub(super) fn in_the_way<Path: PoolPath>(
        &self,
        leases: &Leases<'_, C, Path>,
    ) -> Option<InTheWay> {
        if !matches!(self.is_beside(), Beside::Nobody) {
            return Some(InTheWay::AccessPoint);
        }
        // A stay that is given back ends first.
        if !matches!(
            &leases.primary,
            Primary::Leased(
                _,
                _,
                _,
                PrimaryAt::Runs {
                    ends: Ends::Never,
                    ..
                }
            )
        ) {
            return Some(InTheWay::NotThere);
        }
        let moves = !matches!(
            (&self.pair, &self.out),
            (Pair::Stays, Out::Nothing | Out::Sleep)
        );
        moves.then_some(InTheWay::Move)
    }

    /// The times of a sleep from `now` on, whose way back begins at `back`, or what is in its way.
    pub(super) fn sleeps<Path: PoolPath>(
        &self,
        now: Instant,
        back: Instant,
        policy: &ArbiterPolicy,
        leases: &Leases<'_, C, Path>,
    ) -> Result<SleepAt, InTheWay> {
        if let Some(what) = self.in_the_way(leases) {
            return Err(what);
        }
        let latest = before(back, policy.way());
        if latest <= now {
            return Err(InTheWay::TooShort);
        }
        Ok(SleepAt::Asked {
            from: now,
            latest,
            back,
        })
    }

    pub(super) fn want_access_point<Path: PoolPath>(
        &mut self,
        now: Instant,
        own: C,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        let action = self.coordinator.want_access_point(own);
        // A station that has a channel, or asks for one, says when it has no link.
        let action = match (action, &leases.primary) {
            (None, Primary::Free) => self.coordinator.goes_home(now),
            (action, Primary::Free | Primary::Leased(..) | Primary::Ended(..)) => action,
        };
        self.apply(action, leases, owed);
    }

    pub(super) fn unwant_access_point<Path: PoolPath>(
        &mut self,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        // A start that nobody was told of is none.
        if owed.access_point.starts_next() {
            owed.access_point = ToAccessPoint::Nothing;
            self.coordinator.start_taken_back();
        }
        if self.coordinator.is_awaited() {
            self.pair = Pair::Stays;
        }
        let action = self.coordinator.unwant_access_point();
        self.apply(action, leases, owed);
    }

    pub(super) fn access_point<Path: PoolPath>(
        &mut self,
        fact: AccessPointFact<C>,
        beacon_interval: BeaconInterval,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        match fact {
            AccessPointFact::Running { next_tbtt } => {
                self.coordinator.access_point_running(ApSchedule {
                    channel: self.home,
                    next_tbtt,
                    beacon_interval,
                })
            }
            AccessPointFact::Switches { target, at } => {
                if self.coordinator.schedule().is_some() {
                    self.pair = Pair::Moves { target, at };
                }
            }
            // The join that it was for ends by its deadline.
            AccessPointFact::TooLate => self.coordinator.switch_was_late(),
            AccessPointFact::Stopped => {
                let action = self.coordinator.access_point_stopped();
                // Its announced move went with it.
                self.pair = Pair::Stays;
                let reason = CancelReason::AccessPointStopped;
                // What was placed around its beacons has no place any more.
                leases.cancel_absence(reason);
                match &mut leases.primary {
                    // The join goes alone, and the port with it.
                    Primary::Leased(_, _, _, at @ PrimaryAt::Follows { .. }) => {
                        if let PrimaryAt::Follows { from, .. } = *at {
                            *at = PrimaryAt::Waits {
                                from,
                                ends: Ends::Never,
                            };
                        }
                    }
                    Primary::Leased(_, _, _, PrimaryAt::Away(_, AwayAt::Out(_, end))) => {
                        *end = EndsAs::Cancelled(reason);
                    }
                    Primary::Leased(_, _, _, PrimaryAt::Away(..)) => {
                        let ends = leases.end_primary(EndsAs::Cancelled(reason));
                        self.follow_ends(ends);
                    }
                    Primary::Free | Primary::Leased(..) | Primary::Ended(..) => {}
                }
                self.apply(action, leases, owed);
            }
        }
    }

    pub(super) fn upstream<Path: PoolPath>(
        &mut self,
        now: Instant,
        fact: UpstreamFact<C>,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        let action = match fact {
            UpstreamFact::Connected(channel) => {
                if let Primary::Leased(_, _, _, PrimaryAt::Runs { followed, .. }) =
                    &mut leases.primary
                {
                    *followed = Followed::No;
                }
                self.forgets_the_upstream();
                self.coordinator.station_connected(channel)
            }
            UpstreamFact::SwitchAnnounced { target, mode, at } => {
                leases.cancel_absence(CancelReason::Switch);
                self.cancel_waiting(leases);
                self.coordinator
                    .upstream_switch_announced(now, target, mode, at)
            }
            UpstreamFact::Widened(target) => {
                // A move that was announced goes to where the network is then.
                if let Pair::Stays | Pair::Widens(_) = self.pair {
                    self.pair = Pair::Widens(target);
                }
                return;
            }
            UpstreamFact::Lost => {
                leases.cancel_absence(CancelReason::UpstreamLost);
                self.forgets_the_upstream();
                self.coordinator.upstream_lost(now);
                return;
            }
            UpstreamFact::NoLink => self.coordinator.station_without_link(now),
        };
        self.apply(action, leases, owed);
    }

    /// The link that the port was to go along with is over. A move that our access point announced
    /// stands.
    const fn forgets_the_upstream(&mut self) {
        if self.coordinator.schedule().is_none() || matches!(self.pair, Pair::Widens(_)) {
            self.pair = Pair::Stays;
        }
    }

    /// The port moves for both: a primary lease that did not begin is off, but for the join that the
    /// move is for.
    fn cancel_waiting<Path: PoolPath>(&mut self, leases: &mut Leases<'_, C, Path>) {
        if let Primary::Leased(
            _,
            _,
            _,
            PrimaryAt::Waits { .. } | PrimaryAt::Away(_, AwayAt::NotReady | AwayAt::Ready),
        ) = &leases.primary
        {
            let ends = leases.end_primary(EndsAs::Cancelled(CancelReason::Switch));
            self.follow_ends(ends);
        }
    }

    /// Carry the coordinator's actions out.
    fn apply<Path: PoolPath>(
        &mut self,
        action: Option<CoordinatorAction<C>>,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        if let Some(action) = action {
            match action {
                CoordinatorAction::Switch { target, mode, at } => {
                    owed.access_point =
                        ToAccessPoint::Announce(AccessPointCommand::Switch { target, mode, at });
                }
                CoordinatorAction::Retune { channel, at } => {
                    self.pair = Pair::Moves {
                        target: channel,
                        at,
                    };
                }
                CoordinatorAction::StopAccessPoint => owed.access_point.stops(),
                CoordinatorAction::StartAccessPoint { channel } => {
                    owed.access_point.starts(channel);
                }
                CoordinatorAction::LeaveUpstream(reason) => {
                    leases.cancel_absence(CancelReason::Switch);
                    owed.leave(reason);
                }
            }
        }
    }

    /// The move that was out ended.
    pub(super) fn moved<Path: PoolPath>(
        &mut self,
        done: MoveDone,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        let not_moved = EndsAs::Cancelled(CancelReason::NotMoved);
        // What a lease that was out ends as, by what it was to end as.
        let came = |end| match (done, end) {
            (MoveDone::NotBegun, EndsAs::Ended) => not_moved,
            (MoveDone::NotBegun, EndsAs::Cancelled(_)) | (MoveDone::Moved, _) => end,
        };
        match mem::replace(&mut self.out, Out::Nothing) {
            Out::Nothing => {}
            Out::Absence => {
                if let Absence::Leased(_, _, _, _, AwayAt::Out(_, end)) = &leases.absence {
                    let end = came(*end);
                    leases.end_absence(end);
                }
            }
            Out::Sleep => leases.sleep_ends(SleepEnd::NotBegun),
            Out::Primary => match &mut leases.primary {
                Primary::Leased(_, channel, _, at) => match *at {
                    PrimaryAt::Away(_, AwayAt::Out(_, end)) => {
                        let ends = leases.end_primary(came(end));
                        self.follow_ends(ends);
                    }
                    PrimaryAt::Goes { ends, cancelled } => {
                        let to = *channel;
                        match (done, cancelled) {
                            (MoveDone::Moved, EndsAs::Ended) => {
                                *at = PrimaryAt::Runs {
                                    ends,
                                    followed: Followed::No,
                                    started: Says::Owed,
                                    moved: Says::Told,
                                };
                            }
                            (MoveDone::Moved | MoveDone::NotBegun, _) => {
                                let ends = leases.end_primary(came(cancelled));
                                self.follow_ends(ends);
                            }
                        }
                        if done == MoveDone::Moved {
                            self.stands(to, leases, owed);
                        }
                    }
                    PrimaryAt::Waits { .. }
                    | PrimaryAt::Follows { .. }
                    | PrimaryAt::Runs { .. }
                    | PrimaryAt::Away(_, AwayAt::NotReady | AwayAt::Ready) => {}
                },
                Primary::Free | Primary::Ended(..) => {}
            },
            Out::Widens(target) => match done {
                MoveDone::Moved => {
                    if let Primary::Leased(_, channel, _, PrimaryAt::Runs { moved, .. }) =
                        &mut leases.primary
                    {
                        *channel = target;
                        *moved = Says::Owed;
                    }
                    self.stands(target, leases, owed);
                }
                // Nothing changed: the radio stops, or stays where it was.
                MoveDone::NotBegun => {}
            },
            Out::Pair(target) => match done {
                MoveDone::Moved => self.pair_moved(target, leases, owed),
                // The upstream went, and we said to our clients that we do. None of them is here.
                MoveDone::NotBegun => {
                    self.stop_access_point(owed);
                    self.coordinator.link_ended();
                    owed.leave(LeaveReason::NotMoved);
                    if let Primary::Leased(_, _, _, PrimaryAt::Follows { .. }) = &leases.primary {
                        let ends = leases.end_primary(not_moved);
                        self.follow_ends(ends);
                    }
                }
            },
        }
    }

    /// The radio slept and its gate was open again at `open`.
    pub(super) fn woke<Path: PoolPath>(&mut self, open: Instant, leases: &mut Leases<'_, C, Path>) {
        if let Out::Sleep = self.out {
            self.out = Out::Nothing;
            leases.sleep_ends(SleepEnd::Slept { open });
        }
    }

    /// The port stands on `channel` now, to stay.
    fn stands<Path: PoolPath>(
        &mut self,
        channel: C,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        self.home = channel;
        // A start that nobody was told of was for where the port stood: it is decided anew.
        if owed.access_point.starts_next() {
            owed.access_point = ToAccessPoint::Nothing;
            self.coordinator.start_taken_back();
        }
        let action = self.coordinator.port_moved(channel);
        self.apply(action, leases, owed);
    }

    /// The port moved for the pair: the join that it was for starts, and a lease that runs goes along.
    fn pair_moved<Path: PoolPath>(
        &mut self,
        target: C,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) {
        // What was asked while the port was on its way was placed by where it had been.
        leases.cancel_absence(CancelReason::Switch);
        self.cancel_waiting(leases);
        if let Primary::Leased(_, channel, _, at) = &mut leases.primary {
            match at {
                PrimaryAt::Follows { from, .. } if *channel == target => {
                    *at = PrimaryAt::Runs {
                        ends: Ends::Never,
                        followed: Followed::Yes,
                        started: Says::Owed,
                        moved: Says::Told,
                    };
                }
                PrimaryAt::Runs { moved, .. } if *channel != target => {
                    *channel = target;
                    *moved = Says::Owed;
                }
                PrimaryAt::Waits { .. }
                | PrimaryAt::Follows { .. }
                | PrimaryAt::Goes { .. }
                | PrimaryAt::Runs { .. }
                | PrimaryAt::Away(..) => {}
            }
        }
        self.stands(target, leases, owed);
    }

    /// What is due at `now`, and the move that is to be ordered. Nothing is while one is out.
    pub(super) fn plan<Path: PoolPath>(
        &mut self,
        now: Instant,
        policy: &ArbiterPolicy,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) -> Option<MoveOrder<C>> {
        let Out::Nothing = self.out else {
            return None;
        };
        // An upstream's switch that is still to be said.
        let action = self.coordinator.upstream_leaves(now);
        self.apply(action, leases, owed);

        if let Some(order) = self.plan_pair(now, policy, leases, owed) {
            return Some(order);
        }
        if let Some(order) = self.plan_widening(now, leases) {
            return Some(order);
        }
        self.plan_absence(now, policy, leases)
            .or_else(|| self.plan_primary(now, policy, leases))
    }

    /// The pair's move, once it is due.
    fn plan_pair<Path: PoolPath>(
        &mut self,
        now: Instant,
        policy: &ArbiterPolicy,
        leases: &mut Leases<'_, C, Path>,
        owed: &mut Owed<C>,
    ) -> Option<MoveOrder<C>> {
        let Pair::Moves { target, at } = self.pair else {
            return None;
        };
        if now < before(at, policy.lead) {
            return None;
        }
        let order = match self.is_beside() {
            Beside::Between => return None,
            Beside::Nobody => MoveOrder::Home {
                to: target,
                from: at,
            },
            Beside::AccessPoint => MoveOrder::Bss { to: target, at },
        };
        self.pair = Pair::Stays;
        leases.cancel_absence(CancelReason::Switch);
        self.cancel_waiting(leases);
        if target == self.home {
            self.pair_moved(target, leases, owed);
            return None;
        }
        self.out = Out::Pair(target);
        Some(order)
    }

    /// The way to the wider channel, once no absence is granted: one that is goes first. The station has its link by a
    /// stay that runs, and without one nobody is there to go.
    fn plan_widening<Path: PoolPath>(
        &mut self,
        now: Instant,
        leases: &Leases<'_, C, Path>,
    ) -> Option<MoveOrder<C>> {
        let Pair::Widens(to) = self.pair else {
            return None;
        };
        let stands = self.home.channel();
        // A word of where the port no longer stands is over: the network's next beacon says it anew.
        if !matches!(
            &leases.primary,
            Primary::Leased(_, _, _, PrimaryAt::Runs { .. })
        ) || stands == to.channel()
            || stands.primary() != to.channel().primary()
        {
            self.pair = Pair::Stays;
            return None;
        }
        if leases.absence.is_leased() || matches!(self.is_beside(), Beside::Between) {
            return None;
        }
        self.pair = Pair::Stays;
        self.out = Out::Widens(to);
        Some(MoveOrder::Widens { to, from: now })
    }

    /// Whether an absence of these times is to be ordered at `now`, or why it is off.
    fn goes(
        &self,
        now: Instant,
        span: &Span,
        at: AwayAt,
        policy: &ArbiterPolicy,
    ) -> Result<Goes, CancelReason> {
        if at == AwayAt::NotReady {
            return if now < span.from {
                Ok(Goes::Later)
            } else {
                Err(CancelReason::NotReady)
            };
        }
        if now < before(span.from, policy.lead) {
            return Ok(Goes::Later);
        }
        if let Pair::Moves { at, .. } = self.pair
            && before(at, policy.lead) < span.until
        {
            return Err(CancelReason::Switch);
        }
        if now > span.latest {
            return Err(CancelReason::Late);
        }
        Ok(Goes::Now)
    }

    fn plan_absence<Path: PoolPath>(
        &mut self,
        now: Instant,
        policy: &ArbiterPolicy,
        leases: &mut Leases<'_, C, Path>,
    ) -> Option<MoveOrder<C>> {
        if let Absence::Sleeps(_, at) = &mut leases.absence
            && let SleepAt::Asked { from, latest, back } = *at
        {
            if latest < now {
                leases.sleep_ends(SleepEnd::NotBegun);
                return None;
            }
            *at = SleepAt::Out;
            self.out = Out::Sleep;
            return Some(MoveOrder::Sleep { from, latest, back });
        }
        let Absence::Leased(_, channel, _, span, at) = &mut leases.absence else {
            return None;
        };
        match self.goes(now, span, *at, policy) {
            Ok(Goes::Later) => None,
            Ok(Goes::Now) => {
                *at = AwayAt::Out(Says::Owed, EndsAs::Ended);
                self.out = Out::Absence;
                Some(span.order(*channel))
            }
            Err(reason) => {
                leases.end_absence(EndsAs::Cancelled(reason));
                None
            }
        }
    }

    fn plan_primary<Path: PoolPath>(
        &mut self,
        now: Instant,
        policy: &ArbiterPolicy,
        leases: &mut Leases<'_, C, Path>,
    ) -> Option<MoveOrder<C>> {
        let absent = leases.absence.is_leased();
        let beside = self.is_beside();
        let Primary::Leased(_, channel, _, at) = &mut leases.primary else {
            return None;
        };
        let end = match at {
            PrimaryAt::Away(span, step) => match self.goes(now, span, *step, policy) {
                Ok(Goes::Later) => return None,
                Ok(Goes::Now) => {
                    *step = AwayAt::Out(Says::Owed, EndsAs::Ended);
                    self.out = Out::Primary;
                    return Some(span.order(*channel));
                }
                Err(reason) => EndsAs::Cancelled(reason),
            },
            PrimaryAt::Waits { from, ends } => {
                let (from, ends) = (*from, *ends);
                if self.home.channel().carries(channel.channel()) {
                    if now >= from {
                        *at = PrimaryAt::Runs {
                            ends,
                            followed: Followed::No,
                            started: Says::Owed,
                            moved: Says::Told,
                        };
                    }
                    return None;
                }
                if now < before(from, policy.lead) {
                    return None;
                }
                match beside {
                    Beside::Between => return None,
                    Beside::AccessPoint => EndsAs::Cancelled(CancelReason::AccessPointRuns),
                    Beside::Nobody => {
                        *at = PrimaryAt::Goes {
                            ends,
                            cancelled: EndsAs::Ended,
                        };
                        self.out = Out::Primary;
                        return Some(MoveOrder::Home { to: *channel, from });
                    }
                }
            }
            PrimaryAt::Follows { deadline, .. }
                if now >= *deadline && matches!(self.pair, Pair::Stays | Pair::Widens(_)) =>
            {
                EndsAs::Cancelled(CancelReason::SwitchTimeout)
            }
            PrimaryAt::Runs { ends, .. } => {
                let over = match ends {
                    Ends::Never => false,
                    // The first turn behind its start: what it was waited for took nothing of it.
                    Ends::After(lasts) => {
                        *ends = Ends::At(now.saturating_add(*lasts));
                        false
                    }
                    Ends::At(at) => now >= *at,
                    Ends::Now => true,
                };
                if absent || !over {
                    return None;
                }
                EndsAs::Ended
            }
            PrimaryAt::Follows { .. } | PrimaryAt::Goes { .. } => return None,
        };
        let ends = leases.end_primary(end);
        self.follow_ends(ends);
        None
    }

    pub(super) fn deadline<Path: PoolPath>(
        &self,
        policy: &ArbiterPolicy,
        leases: &Leases<'_, C, Path>,
    ) -> Option<Instant> {
        let Out::Nothing = self.out else {
            return None;
        };
        let between = matches!(self.is_beside(), Beside::Between);
        let away = |span: &Span, at: &AwayAt| match at {
            AwayAt::NotReady => Some(span.from),
            AwayAt::Ready => Some(before(span.from, policy.lead)),
            AwayAt::Out(..) => None,
        };
        let pair = match &self.pair {
            Pair::Moves { at, .. } if !between => Some(before(*at, policy.lead)),
            // It is due as soon as nothing is in its way, whose end is told.
            Pair::Widens(_) if !between && !leases.absence.is_leased() => {
                Some(Instant::from_micros(0))
            }
            Pair::Moves { .. } | Pair::Widens(_) | Pair::Stays => None,
        };
        let absence = match &leases.absence {
            Absence::Leased(_, _, _, span, at) => away(span, at),
            Absence::Sleeps(_, SleepAt::Asked { from, .. }) => Some(*from),
            Absence::Free | Absence::Ended(..) | Absence::Sleeps(..) | Absence::Woke(..) => None,
        };
        let primary = match &leases.primary {
            Primary::Leased(_, channel, _, at) => match at {
                PrimaryAt::Away(span, at) => away(span, at),
                PrimaryAt::Waits { from, .. } => {
                    if self.home.channel().carries(channel.channel()) {
                        Some(*from)
                    } else if between {
                        None
                    } else {
                        Some(before(*from, policy.lead))
                    }
                }
                PrimaryAt::Follows { deadline, .. } => match self.pair {
                    Pair::Stays | Pair::Widens(_) => Some(*deadline),
                    Pair::Moves { .. } => None,
                },
                PrimaryAt::Runs {
                    ends: Ends::At(at), ..
                } if !leases.absence.is_leased() => Some(*at),
                PrimaryAt::Runs { .. } | PrimaryAt::Goes { .. } => None,
            },
            Primary::Free | Primary::Ended(..) => None,
        };
        [pair, absence, primary].into_iter().flatten().min()
    }
}

/// Whether an absence goes.
enum Goes {
    Now,
    Later,
}
