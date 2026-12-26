//! The arbiter of a radio that runs: the port's channel, the one move that is out, the move that the
//! pair owes, and the station's two leases with what each came to.

use core::mem;
use core::num::NonZeroU64;

use oer_portable_time_values::{Duration, Instant, NonZeroDomainDuration};
use oer_protocols_ieee80211_contracts_lower_mac::{Ieee80211Capabilities, SupportedChannel};
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_radio_contracts_installation::PoolPath;

use crate::coordinator::{
    ApFollowPolicy, ApSchedule, ChannelCoordinator, CoordinatorAction, CoordinatorActions, JoinAway,
};
use crate::{
    AbsencePlace, AbsenceRefusal, AccessPointCommand, AccessPointFact, ArbiterPolicy, CancelReason,
    ChannelRequest, Lease, LeaseId, LeasePlace, LeaveReason, MoveDone, MoveOrder, Purpose, Refusal,
    StationNotice, UpstreamFact,
};

/// What the access point is owed: one command, or its stop with the start behind it.
pub(super) enum ToAccessPoint<K> {
    Nothing,
    Stop,
    Restart(SupportedChannel<K>),
    Start(SupportedChannel<K>),
    Announce(AccessPointCommand<K>),
}

impl<K> ToAccessPoint<K> {
    pub(super) fn next(&mut self) -> Option<AccessPointCommand<K>> {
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

    fn starts(&mut self, channel: SupportedChannel<K>) {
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
pub(super) struct Owed<K> {
    pub(super) access_point: ToAccessPoint<K>,
    leave: ToLeave,
}

impl<K> Owed<K> {
    pub(super) const NOTHING: Self = Self {
        access_point: ToAccessPoint::Nothing,
        leave: ToLeave::No,
    };

    /// The station is to leave. The run's own end is the reason above every other.
    pub(super) const fn leave(&mut self, reason: LeaveReason) {
        if !matches!(self.leave, ToLeave::Yes(LeaveReason::PortFailed)) {
            self.leave = ToLeave::Yes(reason);
        }
    }

    pub(super) const fn leaves<'id, Path: PoolPath>(
        &mut self,
    ) -> Option<StationNotice<'id, K, Path>> {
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
    /// From `from` until `until` at the most, which both ways and the shortest listening leave.
    fn new(from: Instant, until: Instant, policy: &ArbiterPolicy) -> Option<Self> {
        let back = until.checked_sub(policy.way())?;
        let latest = back
            .checked_sub(policy.min_listen)?
            .checked_sub(policy.way())?;
        Some(Self {
            from,
            latest,
            back,
            until,
        })
    }

    pub(super) const fn lease<'id, K, Path: PoolPath>(
        &self,
        id: LeaseId<'id, Path>,
        channel: SupportedChannel<K>,
        access_point: Option<SupportedChannel<K>>,
    ) -> Lease<'id, K, Path> {
        Lease {
            id,
            channel,
            from: self.from,
            until: Some(self.until),
            back: Some(self.back),
            access_point,
        }
    }

    fn order<K>(&self, to: SupportedChannel<K>) -> MoveOrder<K> {
        MoveOrder::Absence {
            to,
            from: self.from,
            latest: self.latest,
            back: self.back,
        }
    }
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
        from: Instant,
        ends: Ends,
        /// `Ended` for one that nobody cancelled meanwhile.
        cancelled: EndsAs,
    },
    /// A stay: the port is there.
    Runs {
        from: Instant,
        ends: Ends,
        followed: Followed,
        started: Says,
        moved: Says,
    },
    /// An absence beside the access point.
    Away(Span, AwayAt),
}

impl PrimaryAt {
    pub(super) fn lease<'id, K, Path: PoolPath>(
        &self,
        id: LeaseId<'id, Path>,
        channel: SupportedChannel<K>,
        access_point: Option<SupportedChannel<K>>,
    ) -> Lease<'id, K, Path> {
        let (from, until) = match self {
            Self::Away(span, _) => return span.lease(id, channel, access_point),
            Self::Waits { from, ends }
            | Self::Goes { from, ends, .. }
            | Self::Runs { from, ends, .. } => (
                *from,
                match ends {
                    Ends::At(until) => Some(*until),
                    Ends::Never | Ends::Now => None,
                },
            ),
            Self::Follows { from, .. } => (*from, None),
        };
        Lease {
            id,
            channel,
            from,
            until,
            back: None,
            access_point,
        }
    }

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
pub(super) enum Primary<'id, K, Path: PoolPath> {
    /// The place is the station's.
    Free,
    Leased(
        LeaseId<'id, Path>,
        SupportedChannel<K>,
        LeasePlace<'id, Path>,
        PrimaryAt,
    ),
    /// The station is to have its place back.
    Ended(EndsAs, LeasePlace<'id, Path>),
}

/// The connected station's absence.
pub(super) enum Absence<'id, K, Path: PoolPath> {
    Free,
    Leased(
        LeaseId<'id, Path>,
        SupportedChannel<K>,
        AbsencePlace<'id, Path>,
        Span,
        AwayAt,
    ),
    Ended(EndsAs, AbsencePlace<'id, Path>),
}

/// Both.
pub(super) struct Leases<'id, K, Path: PoolPath> {
    pub(super) primary: Primary<'id, K, Path>,
    pub(super) absence: Absence<'id, K, Path>,
}

impl<'id, K, Path: PoolPath> Leases<'id, K, Path> {
    pub(super) const FREE: Self = Self {
        primary: Primary::Free,
        absence: Absence::Free,
    };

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
            other @ (Absence::Free | Absence::Ended(..)) => other,
        };
    }

    /// The absence is off: at once before its move, and as the port is home behind it.
    fn cancel_absence(&mut self, reason: CancelReason) {
        if let Absence::Leased(_, _, _, _, AwayAt::Out(_, end)) = &mut self.absence {
            *end = EndsAs::Cancelled(reason);
        } else {
            self.end_absence(EndsAs::Cancelled(reason));
        }
    }

    pub(super) fn run_ends(&mut self, reason: CancelReason) -> FollowEnds {
        self.end_absence(EndsAs::Cancelled(reason));
        self.end_primary(EndsAs::Cancelled(reason))
    }

    /// When the primary lease ends, while it runs under this name.
    pub(super) fn runs_as(&self, lease: LeaseId<'id, Path>) -> Option<Ends> {
        match &self.primary {
            Primary::Leased(id, _, _, PrimaryAt::Runs { ends, .. }) if *id == lease => Some(*ends),
            Primary::Free | Primary::Leased(..) | Primary::Ended(..) => None,
        }
    }

    pub(super) fn release(&mut self, lease: LeaseId<'id, Path>) -> FollowEnds {
        let released = CancelReason::Released;
        if let Absence::Leased(id, _, _, _, at) = &self.absence
            && *id == lease
        {
            // One that is out ends by its time.
            if matches!(at, AwayAt::NotReady | AwayAt::Ready) {
                self.end_absence(EndsAs::Cancelled(released));
            }
            return FollowEnds::None;
        }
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
    pub(super) fn notice(&mut self) -> Option<StationNotice<'id, K, Path>> {
        if let Primary::Leased(id, _, _, at) = &mut self.primary {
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
                return Some(StationNotice::LeaseStarted(*id));
            }
        }
        if let Absence::Leased(id, _, _, _, AwayAt::Out(started, _)) = &mut self.absence
            && started.now()
        {
            return Some(StationNotice::AbsenceStarted(*id));
        }
        match mem::replace(&mut self.absence, Absence::Free) {
            Absence::Ended(EndsAs::Ended, place) => {
                return Some(StationNotice::AbsenceEnded(place));
            }
            Absence::Ended(EndsAs::Cancelled(reason), place) => {
                return Some(StationNotice::AbsenceCancelled(reason, place));
            }
            other @ (Absence::Free | Absence::Leased(..)) => self.absence = other,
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
enum Out<K> {
    Nothing,
    /// Of the primary lease.
    Primary,
    /// Of the station's absence.
    Absence,
    /// Of the pair, to this channel.
    Pair(SupportedChannel<K>),
}

/// The move that the port owes the pair: the upstream's when the station is alone, or the access
/// point's.
enum Pair<K> {
    Stays,
    Moves {
        target: SupportedChannel<K>,
        at: Instant,
    },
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
enum Places<K> {
    /// None was asked yet.
    None,
    Round {
        /// The channel that the round began with: the next round begins as it comes again.
        first: SupportedChannel<K>,
        place: u32,
        /// The absences since.
        visits: u32,
    },
}

/// More absences than any round has: the channels are others now, and `first` does not come again.
const LONGEST_ROUND: u32 = 64;

impl<K> Places<K> {
    /// The place of an absence for `channel`, the next one.
    fn next(&mut self, channel: SupportedChannel<K>) -> u32 {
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

pub(super) struct Working<K> {
    coordinator: ChannelCoordinator<K>,
    /// Where the port stands, or comes home to.
    home: SupportedChannel<K>,
    pair: Pair<K>,
    out: Out<K>,
    places: Places<K>,
}

/// `lead` before `at`, or the clock's beginning.
fn before(at: Instant, lead: Duration) -> Instant {
    at.checked_sub(lead).unwrap_or(Instant::from_micros(0))
}

impl<K: Ieee80211Capabilities> Working<K> {
    pub(super) const fn new(policy: ApFollowPolicy, channel: SupportedChannel<K>) -> Self {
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

    pub(super) const fn home(&self) -> SupportedChannel<K> {
        self.home
    }

    /// The channel of the access point that runs.
    pub(super) fn beside(&self) -> Option<SupportedChannel<K>> {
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

    pub(super) fn stop_access_point(&mut self, owed: &mut Owed<K>) {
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
        (channel, dwell): (SupportedChannel<K>, Option<Duration>),
        policy: &ArbiterPolicy,
    ) -> Option<(Instant, Span)> {
        let ways = policy.way().saturating_add(policy.way());
        let length = dwell.map_or(policy.absence, |dwell| {
            dwell
                .max(policy.min_listen.saturating_add(policy.lead))
                .saturating_add(ways)
                .min(policy.absence)
        });
        let (slot, from) = match self.coordinator.schedule() {
            Some(schedule) => {
                let slot = crate::slot(schedule, earliest, policy.guard)?;
                // As far from the next beacon as from the last.
                let taken = length
                    .saturating_add(policy.guard)
                    .saturating_add(policy.guard);
                let room = schedule.beacon_interval.span().saturating_sub(taken);
                let place = self.places.next(channel);
                let behind = stepped(place, room, length.saturating_sub(ways));
                (slot, slot.checked_add(behind)?)
            }
            None => (earliest, earliest),
        };
        let span = Span::new(from, from.checked_add(length)?, policy)?;
        Some((slot, span))
    }

    /// How a primary lease of `request` would go.
    pub(super) fn grants(
        &mut self,
        now: Instant,
        request: &ChannelRequest<K>,
        policy: &ArbiterPolicy,
        owed: &mut Owed<K>,
    ) -> Result<PrimaryAt, Refusal> {
        let away = !self.home.channel().carries(request.channel.channel());
        let dwell = match request.purpose {
            Purpose::Connect => {
                if away && let Some(schedule) = self.coordinator.schedule() {
                    return self.joins_away(now, request.channel, schedule, owed);
                }
                None
            }
            Purpose::Scan { dwell } | Purpose::Search { dwell } => Some(dwell),
        };
        let earliest = match request.purpose {
            Purpose::Search { .. } => self
                .coordinator
                .next_search(policy.search)
                .map_or(now, |next| next.max(now)),
            Purpose::Scan { .. } | Purpose::Connect => now,
        };
        let (at, slot) = if away && self.coordinator.schedule().is_some() {
            let (slot, span) = self
                .span(earliest, (request.channel, dwell), policy)
                .ok_or(Refusal::ScheduleExhausted)?;
            (PrimaryAt::Away(span, AwayAt::Ready), slot)
        } else {
            let ends = match dwell {
                Some(dwell) => Ends::At(
                    earliest
                        .checked_add(policy.way())
                        .and_then(|there| there.checked_add(dwell))
                        .ok_or(Refusal::ScheduleExhausted)?,
                ),
                None => Ends::Never,
            };
            let from = earliest;
            (PrimaryAt::Waits { from, ends }, from)
        };
        // The next one is counted from the interval of this one, wherever in it this one lies.
        if let Purpose::Search { .. } = request.purpose {
            self.coordinator.searches(slot);
        }
        Ok(at)
    }

    /// A join away from the channel of the access point that runs.
    fn joins_away(
        &mut self,
        now: Instant,
        target: SupportedChannel<K>,
        schedule: ApSchedule<K>,
        owed: &mut Owed<K>,
    ) -> Result<PrimaryAt, Refusal> {
        match self.coordinator.station_joining_away(target, now) {
            JoinAway::Follow { count } => {
                let from = schedule
                    .switch_at(now, count)
                    .ok_or(Refusal::ScheduleExhausted)?;
                let deadline = from
                    .checked_add(schedule.beacon_interval.span())
                    .ok_or(Refusal::ScheduleExhausted)?;
                self.coordinator.follow_announced(now);
                owed.access_point = ToAccessPoint::Announce(AccessPointCommand::Switch {
                    target,
                    mode: ChannelSwitchMode::Continue,
                    at: from,
                });
                Ok(PrimaryAt::Follows { from, deadline })
            }
            JoinAway::StopAccessPoint => {
                self.stop_access_point(owed);
                Ok(PrimaryAt::Waits {
                    from: now,
                    ends: Ends::Never,
                })
            }
            JoinAway::Refused => Err(Refusal::Unservable),
            JoinAway::TooSoon { retry_at } => Err(Refusal::TooSoon { retry_at }),
            JoinAway::ScheduleExhausted => Err(Refusal::ScheduleExhausted),
        }
    }

    /// The times of an absence from a primary lease that `ends` so.
    pub(super) fn absence(
        &mut self,
        now: Instant,
        ChannelRequest { channel, purpose }: ChannelRequest<K>,
        ends: Ends,
        policy: &ArbiterPolicy,
    ) -> Result<Span, AbsenceRefusal> {
        let dwell = match purpose {
            Purpose::Scan { dwell } | Purpose::Search { dwell } => Some(dwell),
            Purpose::Connect => None,
        };
        let span = now
            .checked_add(policy.preparation)
            .and_then(|earliest| self.span(earliest, (channel, dwell), policy))
            .map(|(_, span)| span)
            .ok_or(AbsenceRefusal::ScheduleExhausted)?;
        match ends {
            Ends::Never => Ok(span),
            Ends::Now => Err(AbsenceRefusal::PrimaryEnds { at: now }),
            Ends::At(at) if at >= span.until => Ok(span),
            Ends::At(at) => Span::new(span.from, at, policy)
                .filter(|span| span.from <= span.latest)
                .ok_or(AbsenceRefusal::PrimaryEnds { at }),
        }
    }

    pub(super) fn want_access_point<Path: PoolPath>(
        &mut self,
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) {
        let actions = self.coordinator.want_access_point();
        self.apply(actions, leases, owed);
    }

    pub(super) fn access_point<Path: PoolPath>(
        &mut self,
        fact: AccessPointFact<K>,
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) {
        match fact {
            AccessPointFact::Running {
                channel,
                next_tbtt,
                beacon_interval,
            } => self.coordinator.access_point_running(ApSchedule {
                channel,
                next_tbtt,
                beacon_interval,
            }),
            AccessPointFact::Switches { target, at } => {
                if self.coordinator.schedule().is_some() {
                    self.pair = Pair::Moves { target, at };
                }
            }
            // The join that it was for ends by its deadline.
            AccessPointFact::TooLate => self.coordinator.switch_was_late(),
            AccessPointFact::Stopped => {
                let actions = self.coordinator.access_point_stopped();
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
                self.apply(actions, leases, owed);
            }
        }
    }

    pub(super) fn upstream<Path: PoolPath>(
        &mut self,
        now: Instant,
        fact: UpstreamFact<K>,
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) {
        let actions = match fact {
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
            UpstreamFact::Lost => {
                leases.cancel_absence(CancelReason::UpstreamLost);
                self.forgets_the_upstream();
                self.coordinator.upstream_lost(now);
                return;
            }
            UpstreamFact::Found(channel) => self.coordinator.upstream_found(now, channel),
            UpstreamFact::JoinFailed => {
                self.coordinator.join_failed();
                return;
            }
            UpstreamFact::NotFound => self.coordinator.upstream_rescan_failed(now),
        };
        self.apply(actions, leases, owed);
    }

    /// The link that the port was to go along with is over. A move that our access point announced
    /// stands.
    const fn forgets_the_upstream(&mut self) {
        if self.coordinator.schedule().is_none() {
            self.pair = Pair::Stays;
        }
    }

    /// The port moves for both: a primary lease that did not begin is off, but for the join that the
    /// move is for.
    fn cancel_waiting<Path: PoolPath>(&mut self, leases: &mut Leases<'_, K, Path>) {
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
        actions: CoordinatorActions<K>,
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) {
        for action in actions {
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
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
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
            Out::Primary => match &mut leases.primary {
                Primary::Leased(_, channel, _, at) => match *at {
                    PrimaryAt::Away(_, AwayAt::Out(_, end)) => {
                        let ends = leases.end_primary(came(end));
                        self.follow_ends(ends);
                    }
                    PrimaryAt::Goes {
                        from,
                        ends,
                        cancelled,
                    } => {
                        let to = *channel;
                        match (done, cancelled) {
                            (MoveDone::Moved, EndsAs::Ended) => {
                                *at = PrimaryAt::Runs {
                                    from,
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

    /// The port stands on `channel` now, to stay.
    fn stands<Path: PoolPath>(
        &mut self,
        channel: SupportedChannel<K>,
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) {
        self.home = channel;
        // A start that nobody was told of was for where the port stood: it is decided anew.
        if owed.access_point.starts_next() {
            owed.access_point = ToAccessPoint::Nothing;
            self.coordinator.start_taken_back();
        }
        let actions = self.coordinator.port_moved(channel);
        self.apply(actions, leases, owed);
    }

    /// The port moved for the pair: the join that it was for starts, and a lease that runs goes along.
    fn pair_moved<Path: PoolPath>(
        &mut self,
        target: SupportedChannel<K>,
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) {
        // What was asked while the port was on its way was placed by where it had been.
        leases.cancel_absence(CancelReason::Switch);
        self.cancel_waiting(leases);
        if let Primary::Leased(_, channel, _, at) = &mut leases.primary {
            match at {
                PrimaryAt::Follows { from, .. } if *channel == target => {
                    *at = PrimaryAt::Runs {
                        from: *from,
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
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) -> Option<MoveOrder<K>> {
        let Out::Nothing = self.out else {
            return None;
        };
        // A lost upstream past the loss policy: the access point stops and
        // the station scans alone.
        if let Some(due) = self.coordinator.upstream_loss_due(policy.loss)
            && now >= due
        {
            let actions = self.coordinator.upstream_rescan();
            self.apply(actions, leases, owed);
        }
        // An upstream's switch that is still to be said.
        let actions = self.coordinator.upstream_leaves(now);
        self.apply(actions, leases, owed);

        if let Some(order) = self.plan_pair(now, policy, leases, owed) {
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
        leases: &mut Leases<'_, K, Path>,
        owed: &mut Owed<K>,
    ) -> Option<MoveOrder<K>> {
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
        leases: &mut Leases<'_, K, Path>,
    ) -> Option<MoveOrder<K>> {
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
        leases: &mut Leases<'_, K, Path>,
    ) -> Option<MoveOrder<K>> {
        let absent = matches!(leases.absence, Absence::Leased(..));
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
                            from,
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
                            from,
                            ends,
                            cancelled: EndsAs::Ended,
                        };
                        self.out = Out::Primary;
                        return Some(MoveOrder::Home { to: *channel, from });
                    }
                }
            }
            PrimaryAt::Follows { deadline, .. }
                if now >= *deadline && matches!(self.pair, Pair::Stays) =>
            {
                EndsAs::Cancelled(CancelReason::SwitchTimeout)
            }
            PrimaryAt::Runs { ends, .. } => {
                let over = match ends {
                    Ends::Never => false,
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
        leases: &Leases<'_, K, Path>,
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
            Pair::Moves { .. } | Pair::Stays => None,
        };
        let absence = match &leases.absence {
            Absence::Leased(_, _, _, span, at) => away(span, at),
            Absence::Free | Absence::Ended(..) => None,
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
                    Pair::Stays => Some(*deadline),
                    Pair::Moves { .. } => None,
                },
                PrimaryAt::Runs {
                    ends: Ends::At(at), ..
                } if absence.is_none() => Some(*at),
                PrimaryAt::Runs { .. } | PrimaryAt::Goes { .. } => None,
            },
            Primary::Free | Primary::Ended(..) => None,
        };
        let loss = self.coordinator.upstream_loss_due(policy.loss);
        [pair, absence, primary, loss].into_iter().flatten().min()
    }
}

/// Whether an absence goes.
enum Goes {
    Now,
    Later,
}
