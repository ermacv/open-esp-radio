//! The channel of a port that a station and an access point share.
//!
//! One radio serves both interfaces, so the port has one channel. The
//! station's BSS (the upstream) decides it: the access point beside the
//! station follows the upstream. Wherever the station is it may be too: the
//! channels of an instance with both are
//! [`BssChannel`](oer_protocols_ieee80211_contracts_lower_mac::BssChannel)s.
//! The [`ChannelCoordinator`] decides each move and the port's owner carries
//! it out: the coordinator takes the station's and the access point's facts
//! as values and answers with [`CoordinatorAction`]s; it has no clock,
//! executor or port of its own.
//!
//! - **The upstream announces a move.** The access point announces the same
//!   move to its peers, counting the beacons it still sends before the
//!   upstream's switch instant, in the upstream's mode; when not one fits,
//!   it counts one and tells its peers to stop transmitting. The port moves
//!   once, at the access point's TBTT where its switch is due: the station
//!   follows the upstream at most one beacon interval late.
//! - **The upstream goes to another band.** The station leaves it, whoever is
//!   beside it, and the port stays: what an association derives of its band,
//!   its rates, slot and protection, holds in that one alone. It joins anew
//!   there, and the join meets the access point as any other does. A channel
//!   that is none of the instance's is never told here.
//! - **The upstream is lost without an announcement.** The access point
//!   keeps its channel and the station searches for the upstream in short
//!   absences from it, one after each of the access point's TBTTs while the
//!   search is dense, one about every [`ApSearchPolicy::sparse_interval`]
//!   after that. Found on the access point's channel, the station joins it
//!   again; found elsewhere, it is joined as any network elsewhere is.
//! - **The upstream stays lost.** An [`UpstreamLossPolicy`] bounds the
//!   search: the first channel that the station asks for [`UpstreamLossPolicy::after`]
//!   the loss stops the access point,
//!   the station scans alone and joins the upstream, and the access point
//!   starts on the upstream's channel ([`ChannelCoordinator::upstream_rescan`]).
//! - **An access point that gave way goes back.** Whatever it stopped for, the
//!   search or a move that did not begin, it keeps the channel that it ran on.
//!   As the station has no link and seeks none, the port goes there and the
//!   access point starts ([`ChannelCoordinator::station_without_link`]); the
//!   loss counts again from then.

use core::num::NonZeroU8;

use oer_portable_time_values::{Duration, Instant, Monotonic};
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;

use crate::LeaveReason;

/// How the access point follows the upstream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApFollowPolicy {
    /// The beacons that announce a move the coordinator starts itself (to
    /// where a lost upstream was found, or where the station joins).
    /// Zero is rejected when the policy is built, before any move:
    /// ```compile_fail,E0308
    /// use oer_protocols_ieee80211_core_arbiter::coordinator::ApFollowPolicy;
    /// let policy = ApFollowPolicy {
    ///     announce_count: 0,
    ///     ..ApFollowPolicy::DEFAULT
    /// };
    /// ```
    /// A nonzero count is carried unchanged into the announcement:
    /// ```
    /// use core::num::NonZeroU8;
    /// use oer_protocols_ieee80211_core_arbiter::coordinator::ApFollowPolicy;
    /// let policy = ApFollowPolicy {
    ///     announce_count: NonZeroU8::MIN,
    ///     ..ApFollowPolicy::DEFAULT
    /// };
    /// assert_eq!(policy.announce_count.get(), 1);
    /// ```
    pub announce_count: NonZeroU8,
    /// The shortest time between two moves of the access point to where
    /// the station joins, counted from their announcements: within it a
    /// join elsewhere is refused ([`JoinAway::TooSoon`]). It doubles after
    /// each failed join that followed a move, up to
    /// [`Self::max_follow_interval`], and comes back to this once the
    /// station connects.
    pub min_follow_interval: Duration,
    /// The ceiling of the doubled follow interval.
    pub max_follow_interval: Duration,
}

impl ApFollowPolicy {
    /// Five beacons announce a move of its own; at most one move to where the
    /// station joins every 30 s, doubled after each failed join up to 480 s.
    ///
    /// Owner policy (2026-10-18 confirmation).
    pub const DEFAULT: Self = Self {
        announce_count: const { NonZeroU8::new(5).unwrap() },
        min_follow_interval: Duration::from_secs(30),
        max_follow_interval: Duration::from_secs(480),
    };
}

/// How the station searches for an upstream lost without an announcement.
///
/// Channel traversal belongs to the station, so this policy has no channel list:
/// ```compile_fail,E0599
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ApSearchPolicy;
/// let policy = ApSearchPolicy::new(&[]);
/// ```
/// Timing is a value independent of the station's channel storage:
/// ```
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ApSearchPolicy;
/// let policy = ApSearchPolicy::DEFAULT;
/// assert!(policy.sparse_interval > oer_portable_time_values::Duration::ZERO);
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApSearchPolicy {
    /// How long the search takes one absence per beacon interval.
    pub dense_period: Duration,
    /// The spacing of absences after the dense period.
    pub sparse_interval: Duration,
}

impl ApSearchPolicy {
    /// One absence per beacon interval for 30 s, then about one a second.
    pub const DEFAULT: Self = Self {
        dense_period: Duration::from_secs(30),
        sparse_interval: Duration::from_secs(1),
    };
}

/// What the pair does when its upstream stays lost.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpstreamLossAction {
    /// Stop the access point (its peers released, its BSS closed), let the
    /// station scan alone for the upstream and join it, then start the
    /// access point on the upstream's channel. A scan that finds no
    /// upstream starts the access point again on its previous channel; the
    /// next attempt follows [`UpstreamLossPolicy::after`] later.
    RescanAndRestart,
}

/// When and how the pair gives up waiting for a lost upstream on the
/// access point's channel. Both fields are mandatory: there is no implicit
/// wait without end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UpstreamLossPolicy {
    /// How long after the loss, or after a scan that found no upstream, a
    /// channel that the station asks for runs the action. A station that asks
    /// for none leaves the access point alone.
    pub after: Duration,
    pub action: UpstreamLossAction,
}

impl UpstreamLossPolicy {
    /// After 30 s, stop the access point, scan and restart it.
    ///
    /// Owner policy (2026-10-18 confirmation).
    pub const DEFAULT: Self = Self {
        after: Duration::from_secs(30),
        action: UpstreamLossAction::RescanAndRestart,
    };
}

/// What the port's owner does for the coordinator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CoordinatorAction<C> {
    /// The access point announces a move of its BSS to `target`, at its first
    /// target time that is not before `at`. Its own word of when it switches moves the port.
    Switch {
        target: C,
        mode: ChannelSwitchMode,
        at: Instant,
    },
    /// Move the port to `channel` at `at`, for every interface, tell each
    /// client its switch is done and report it
    /// ([`ChannelCoordinator::port_moved`]).
    Retune { channel: C, at: Instant },
    /// Release the access point's peers and close its BSS.
    StopAccessPoint,
    /// Start the access point on `channel`.
    StartAccessPoint { channel: C },
    /// The station leaves the upstream.
    LeaveUpstream(LeaveReason),
}

/// How the access point meets a station that joins away from its channel
/// ([`ChannelCoordinator::station_joining_away`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum JoinAway {
    /// The access point announces its move to the station's channel in its
    /// next `count` beacons; the station joins once the port moved. An
    /// announced move is never withdrawn: the access point stays there
    /// whether the station joins or not.
    Follow { count: NonZeroU8 },
    /// The access point moved to where the station joins less than
    /// [`ApFollowPolicy::min_follow_interval`] ago; the station may try
    /// again at `retry_at`.
    TooSoon { retry_at: Instant },
}

/// The access point's schedule, which counts and absences follow.
/// Raw durations cannot construct a schedule; zero must be rejected before
/// publishing an AP fact:
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ApSchedule;
/// use oer_protocols_ieee80211_contracts_lower_mac::SupportedChannel;
/// fn raw_interval<C>(channel: C) -> ApSchedule<C> {
///     ApSchedule { channel, next_tbtt: oer_portable_time_values::Instant::from_micros(0),
///         beacon_interval: oer_portable_time_values::Duration::ZERO }
/// }
/// ```
///
/// The channel must already be accepted by the backend:
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ApSchedule;
/// use oer_protocols_ieee80211_wire::channel::Channel;
/// use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
/// use oer_portable_time_values::Instant;
/// fn raw_schedule<C>(channel: Channel) -> ApSchedule<C> {
///     ApSchedule {
///         channel,
///         next_tbtt: Instant::from_micros(100),
///         beacon_interval: BeaconInterval::new(TimeUnits::new(100)).unwrap(),
///     }
/// }
/// ```
/// A checked channel is carried unchanged into the schedule:
/// ```
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ApSchedule;
/// use oer_protocols_ieee80211_contracts_lower_mac::SupportedChannel;
/// use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
/// use oer_portable_time_values::Instant;
/// fn checked_schedule<C>(channel: C) -> ApSchedule<C> {
///     ApSchedule {
///         channel,
///         next_tbtt: Instant::from_micros(100),
///         beacon_interval: BeaconInterval::new(TimeUnits::new(100)).unwrap(),
///     }
/// }
/// ```
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApSchedule<C> {
    pub channel: C,
    /// Its next TBTT.
    pub next_tbtt: Instant,
    pub beacon_interval: BeaconInterval,
}

impl<C> ApSchedule<C> {
    /// When our BSS switches by the upstream's word of `at`, told at `now`, and what its clients do
    /// until then: at that instant, or behind the one beacon that has to say so, where none goes
    /// before it.
    fn follows(
        &self,
        now: Instant,
        (mode, at): (ChannelSwitchMode, Instant),
    ) -> (ChannelSwitchMode, Instant) {
        if crate::slot(self, now, Duration::ZERO) < at {
            return (mode, at);
        }
        let behind_one = self.switch_at(now, NonZeroU8::MIN);
        (ChannelSwitchMode::StopTransmitting, behind_one)
    }

    /// When a switch announced at `now` in the next `count` beacons is
    /// due: at the TBTT after the last of them.
    pub fn switch_at(&self, now: Instant, count: NonZeroU8) -> Instant {
        let offset = self
            .beacon_interval
            .span::<Monotonic>()
            .saturating_mul(u64::from(count.get()));
        crate::slot(self, now, Duration::ZERO).saturating_add(offset)
    }
}

/// Where the upstream is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Upstream<C> {
    /// The station is not connected.
    None,
    Connected(C),
    /// Connected, and it goes to `target` at `at`: our access point is to say so, once it runs.
    Leaving {
        channel: C,
        target: C,
        mode: ChannelSwitchMode,
        at: Instant,
    },
    /// Connected, and the port goes with it to `target`, by our access point's word or at `at`: no
    /// access point starts before it is there.
    Goes {
        channel: C,
        target: C,
        at: Instant,
    },
    /// Lost without an announcement, searched for since `since`; the last absence of the search
    /// began at `last`.
    Searching {
        since: Instant,
        last: Option<Instant>,
    },
}

/// Where the access point is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AccessPoint<C> {
    /// Not started, or stopped.
    Stopped(Home<C>),
    /// Asked to start on the channel and not running yet.
    Starting(C),
    Running(ApSchedule<C>),
    /// Asked to stop, and not stopped yet: its BSS may still be there.
    Stopping(Home<C>),
}

/// Where an access point that does not run goes back to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Home<C> {
    /// Nowhere: it did not run, or it stopped by itself, and its owner starts it.
    None,
    /// It gave way to the station, and ran on this channel. As the station has no link and seeks none
    /// it goes back.
    Kept(C),
    /// The station has none: the port goes there from this instant on, and it starts there.
    Awaits(C, Instant),
}

impl<C: Copy> Home<C> {
    /// The station has no link at `now`, and seeks none.
    const fn awaited(self, now: Instant) -> Self {
        match self {
            Self::Kept(channel) => Self::Awaits(channel, now),
            Self::None | Self::Awaits(..) => self,
        }
    }

    /// The port's way there, once it is awaited.
    const fn way(self) -> Option<CoordinatorAction<C>> {
        match self {
            Self::Awaits(channel, at) => Some(CoordinatorAction::Retune { channel, at }),
            Self::None | Self::Kept(_) => None,
        }
    }
}

/// Decides the shared port's channel; see the module documentation.
///
/// Facts cannot introduce an unchecked channel:
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ChannelCoordinator;
/// use oer_protocols_ieee80211_wire::channel::Channel;
/// fn raw_fact<C: oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel>(
///     coordinator: &mut ChannelCoordinator<C>, channel: Channel,
/// ) {
///     let _ = coordinator.station_connected(channel);
/// }
/// ```
///
/// The arbiter owns search timing; the coordinator has no independent poll loop:
/// ```compile_fail,E0599
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ChannelCoordinator;
/// use oer_portable_time_values::Instant;
/// fn separate_loop<C: oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel>(
///     coordinator: &mut ChannelCoordinator<C>, now: Instant,
/// ) {
///     coordinator.poll(now);
/// }
/// ```
///
/// Its protocol state cannot be copied into a second owner:
/// ```compile_fail,E0382
/// use oer_protocols_ieee80211_core_arbiter::coordinator::ChannelCoordinator;
/// fn duplicate<C>(coordinator: ChannelCoordinator<C>) {
///     let first = coordinator;
///     let second = coordinator;
/// }
/// ```
/// One owner can consume facts and move its coordinator:
/// ```
/// use oer_protocols_ieee80211_core_arbiter::coordinator::{ApFollowPolicy, ChannelCoordinator};
/// use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
/// fn accept<C: InstanceChannel>(channel: C) {
///     let mut coordinator = ChannelCoordinator::new(ApFollowPolicy::DEFAULT);
///     let _action = coordinator.station_connected(channel); // the owner carries it out
///     let owner = coordinator;
///     let _ = owner;
/// }
/// ```
#[derive(Debug)]
pub struct ChannelCoordinator<C> {
    policy: ApFollowPolicy,
    upstream: Upstream<C>,
    access_point: AccessPoint<C>,
    /// The access point should run: its owner wants it, the search of a
    /// lost upstream may have stopped it. One that stopped by itself is wanted
    /// again by its owner's word alone.
    wanted: bool,
    /// The access point's moves to where the station joins.
    follows: Follows,
}

/// The access point's moves to where the station joins, and how soon the next may be.
#[derive(Clone, Copy, Debug)]
enum Follows {
    /// It announced none yet: the first waits for nothing.
    Never,
    /// It announced the last at `at`, and the next waits for `interval` behind it.
    Since { at: Instant, interval: Duration },
}

impl<C: InstanceChannel> ChannelCoordinator<C> {
    pub const fn new(policy: ApFollowPolicy) -> Self {
        Self {
            policy,
            upstream: Upstream::None,
            access_point: AccessPoint::Stopped(Home::None),
            wanted: false,
            follows: Follows::Never,
        }
    }

    /// A join the access point moved for failed: the next follow waits
    /// twice as long, up to the policy's ceiling.
    pub fn follow_failed(&mut self) {
        if let Follows::Since { interval, .. } = &mut self.follows {
            *interval = interval
                .saturating_mul(2)
                .lesser(self.policy.max_follow_interval);
        }
    }

    /// The station, beside the running access point, joins on a channel
    /// away from the access point's, at `now`: the access point follows, and
    /// the policy decides how soon again. This inspection changes no state: the arbiter
    /// commits the announcement only after its complete schedule fits.
    pub fn station_joining_away(&self, now: Instant) -> JoinAway {
        if let Follows::Since { at, interval } = self.follows {
            let retry_at = at.saturating_add(interval);
            if now < retry_at {
                return JoinAway::TooSoon { retry_at };
            }
        }
        JoinAway::Follow {
            count: self.policy.announce_count,
        }
    }

    /// Commit the follow whose announcement and timeout the arbiter admitted.
    pub(super) fn follow_announced(&mut self, now: Instant) {
        let interval = match self.follows {
            Follows::Never => self.policy.min_follow_interval,
            Follows::Since { interval, .. } => interval,
        };
        self.follows = Follows::Since { at: now, interval };
    }

    /// Its owner wants the access point to run: on the upstream's channel beside a connected station,
    /// and on `own` without one ([`Self::goes_home`]). One that gave way goes back to where it ran.
    pub fn want_access_point(&mut self, own: C) -> Option<CoordinatorAction<C>> {
        self.wanted = true;
        if let AccessPoint::Stopped(home @ Home::None) | AccessPoint::Stopping(home @ Home::None) =
            &mut self.access_point
        {
            *home = Home::Kept(own);
        }
        self.start_if_wanted()
    }

    /// The station has no link at `now` and asks for no channel: a wanted access point that does not run
    /// goes to its own.
    pub(super) fn goes_home(&mut self, now: Instant) -> Option<CoordinatorAction<C>> {
        match self.upstream {
            Upstream::None => self.station_without_link(now),
            Upstream::Connected(_)
            | Upstream::Leaving { .. }
            | Upstream::Goes { .. }
            | Upstream::Searching { .. } => None,
        }
    }

    /// Its owner wants the access point no more: it stops, and nothing starts it or moves the port for
    /// it.
    pub fn unwant_access_point(&mut self) -> Option<CoordinatorAction<C>> {
        self.wanted = false;
        match &mut self.access_point {
            AccessPoint::Stopped(home) | AccessPoint::Stopping(home) => {
                *home = Home::None;
                None
            }
            AccessPoint::Starting(_) | AccessPoint::Running(_) => {
                self.access_point = AccessPoint::Stopping(Home::None);
                Some(CoordinatorAction::StopAccessPoint)
            }
        }
    }

    /// Whether the port is to move for the access point's own way back.
    pub(super) const fn is_awaited(&self) -> bool {
        matches!(
            (&self.access_point, &self.upstream),
            (
                AccessPoint::Stopped(Home::Awaits(..)) | AccessPoint::Stopping(Home::Awaits(..)),
                Upstream::None | Upstream::Connected(_) | Upstream::Searching { .. }
            )
        )
    }

    /// The station connected to the upstream on `channel`.
    pub fn station_connected(&mut self, channel: C) -> Option<CoordinatorAction<C>> {
        if let Follows::Since { interval, .. } = &mut self.follows {
            *interval = self.policy.min_follow_interval;
        }
        self.upstream = Upstream::Connected(channel);
        self.start_if_wanted()
    }

    /// The port moved to `channel`, as a [`CoordinatorAction::Retune`]
    /// asked: a stopped access point may start there. The station owns its
    /// join lease and starts joining when that lease becomes ready.
    pub fn port_moved(&mut self, channel: C) -> Option<CoordinatorAction<C>> {
        match &mut self.access_point {
            // One that is to go with the upstream from here waits for that: nobody here would hear that it does.
            AccessPoint::Stopped(Home::Awaits(home, _))
                if *home == channel && !matches!(self.upstream, Upstream::Goes { .. }) =>
            {
                self.access_point = AccessPoint::Starting(channel);
                return Some(CoordinatorAction::StartAccessPoint { channel });
            }
            AccessPoint::Running(schedule) => schedule.channel = channel,
            AccessPoint::Stopped(_) | AccessPoint::Starting(_) | AccessPoint::Stopping(_) => {}
        }
        match self.upstream {
            Upstream::Connected(_) => self.upstream = Upstream::Connected(channel),
            Upstream::Leaving { target, .. } | Upstream::Goes { target, .. }
                if target == channel =>
            {
                self.upstream = Upstream::Connected(channel);
            }
            Upstream::None
            | Upstream::Leaving { .. }
            | Upstream::Goes { .. }
            | Upstream::Searching { .. } => {}
        }
        self.start_if_wanted()
    }

    /// The access point runs on `schedule`'s channel; its next TBTT is
    /// `schedule.next_tbtt`. Repeated at each TBTT, it keeps counts and
    /// absences on the access point's schedule.
    pub fn access_point_running(&mut self, schedule: ApSchedule<C>) {
        match self.access_point {
            // One that is to stop may say so once more before it did.
            AccessPoint::Stopping(_) => return,
            AccessPoint::Starting(_) | AccessPoint::Stopped(_) | AccessPoint::Running(_) => {}
        }
        self.access_point = AccessPoint::Running(schedule);
    }

    /// The access point stopped: what moves the port from here on. That is the upstream's switch, whose
    /// announcement is not waited for any more, or its own way back. One that was asked
    /// to stop starts again beside a connected station; one that stopped by itself is its owner's to
    /// start.
    pub fn access_point_stopped(&mut self) -> Option<CoordinatorAction<C>> {
        let was = core::mem::replace(&mut self.access_point, AccessPoint::Stopped(Home::None));
        let AccessPoint::Stopping(home) = was else {
            self.wanted = false;
            // It goes with the upstream's switch, which it was to announce, all the same.
            return self.upstream_goes();
        };
        self.access_point = AccessPoint::Stopped(home);
        match (self.upstream, home) {
            (Upstream::Goes { .. }, _) => self.upstream_goes(),
            (_, Home::Awaits(..)) => home.way(),
            (_, Home::None | Home::Kept(_)) => self.start_if_wanted(),
        }
    }

    /// The port goes with the upstream's switch, when one is on its way.
    const fn upstream_goes(&self) -> Option<CoordinatorAction<C>> {
        match self.upstream {
            Upstream::Goes { target, at, .. } => Some(CoordinatorAction::Retune {
                channel: target,
                at,
            }),
            Upstream::None
            | Upstream::Connected(_)
            | Upstream::Leaving { .. }
            | Upstream::Searching { .. } => None,
        }
    }

    /// The access point was not told to start after all.
    pub(super) fn start_taken_back(&mut self) {
        if let AccessPoint::Starting(channel) = self.access_point {
            self.access_point = AccessPoint::Stopped(Home::Kept(channel));
        }
    }

    /// The access point is to give way to the station: whether it was to run.
    pub(super) const fn stop_access_point(&mut self) -> bool {
        match self.access_point {
            AccessPoint::Stopped(_) | AccessPoint::Stopping(_) => false,
            AccessPoint::Starting(channel) | AccessPoint::Running(ApSchedule { channel, .. }) => {
                self.access_point = AccessPoint::Stopping(Home::Kept(channel));
                true
            }
        }
    }

    /// Its schedule, while it runs.
    pub(super) const fn schedule(&self) -> Option<ApSchedule<C>> {
        match self.access_point {
            AccessPoint::Running(schedule) => Some(schedule),
            AccessPoint::Stopped(_) | AccessPoint::Starting(_) | AccessPoint::Stopping(_) => None,
        }
    }

    /// Whether there is no BSS of ours, nor one on its way up or down: the port may move for the
    /// station alone.
    pub(super) const fn station_is_alone(&self) -> bool {
        matches!(self.access_point, AccessPoint::Stopped(_))
    }

    /// When the next absence of the search may begin: one a beacon interval while the search is
    /// dense, sparser after. `None` while the search has had none.
    pub(super) fn next_search(&self, policy: ApSearchPolicy) -> Option<Instant> {
        let (
            Upstream::Searching {
                since,
                last: Some(last),
            },
            AccessPoint::Running(schedule),
        ) = (self.upstream, self.access_point)
        else {
            return None;
        };
        let spacing = if last < since.saturating_add(policy.dense_period) {
            schedule.beacon_interval.span()
        } else {
            policy.sparse_interval
        };
        Some(last.saturating_add(spacing))
    }

    /// An absence of the search begins at `from`.
    pub(super) fn searches(&mut self, from: Instant) {
        if let Upstream::Searching { since, .. } = self.upstream {
            self.upstream = Upstream::Searching {
                since,
                last: Some(from),
            };
        }
    }

    /// The upstream announced a move to `target` at `at`, in `mode`. One to another band
    /// ends the link, and nothing of ours moves.
    pub fn upstream_switch_announced(
        &mut self,
        now: Instant,
        target: C,
        mode: ChannelSwitchMode,
        at: Instant,
    ) -> Option<CoordinatorAction<C>> {
        if let Upstream::Connected(channel)
        | Upstream::Leaving { channel, .. }
        | Upstream::Goes { channel, .. } = self.upstream
        {
            if channel.channel().band() != target.channel().band() {
                self.upstream = Upstream::None;
                return Some(CoordinatorAction::LeaveUpstream(LeaveReason::AnotherBand));
            }
            // What was put off before is of an older word of the upstream's.
            self.upstream = Upstream::Connected(channel);
        }
        let retune = CoordinatorAction::Retune {
            channel: target,
            at,
        };
        let schedule = match self.access_point {
            AccessPoint::Running(schedule) => schedule,
            // It says it once it runs, or the port goes without it.
            AccessPoint::Starting(_) => {
                self.leaves_later(target, (mode, at));
                return None;
            }
            // The station is the port's only user: the port moves with the
            // upstream.
            AccessPoint::Stopped(_) | AccessPoint::Stopping(_) => {
                self.port_goes(target, at);
                return Some(retune);
            }
        };
        let (mode, at) = schedule.follows(now, (mode, at));
        self.port_goes(target, at);
        Some(CoordinatorAction::Switch { target, mode, at })
    }

    /// The access point says that no beacon was left to announce the upstream's switch: it is told
    /// anew, of a later time.
    pub(super) fn switch_was_late(&mut self) {
        if let Upstream::Goes {
            channel,
            target,
            at,
        } = self.upstream
        {
            self.upstream = Upstream::Leaving {
                channel,
                target,
                mode: ChannelSwitchMode::StopTransmitting,
                at,
            };
        }
    }

    fn port_goes(&mut self, target: C, at: Instant) {
        if let Upstream::Connected(channel) = self.upstream {
            self.upstream = Upstream::Goes {
                channel,
                target,
                at,
            };
        }
    }

    fn leaves_later(&mut self, target: C, (mode, at): (ChannelSwitchMode, Instant)) {
        if let Upstream::Connected(channel) = self.upstream {
            self.upstream = Upstream::Leaving {
                channel,
                target,
                mode,
                at,
            };
        }
    }

    /// The upstream's switch that is still to be said, at `now`, by where the access point is by then:
    /// it says it, or a port that it left moves with the upstream. One that starts is waited for.
    pub(super) fn upstream_leaves(&mut self, now: Instant) -> Option<CoordinatorAction<C>> {
        if matches!(self.access_point, AccessPoint::Starting(_)) {
            return None;
        }
        match self.upstream {
            Upstream::Leaving {
                target, mode, at, ..
            } => self.upstream_switch_announced(now, target, mode, at),
            Upstream::None
            | Upstream::Goes { .. }
            | Upstream::Connected(_)
            | Upstream::Searching { .. } => None,
        }
    }

    /// The station lost the upstream without an announcement at `now`.
    pub fn upstream_lost(&mut self, now: Instant) {
        self.upstream = match self.access_point {
            // The access point holds its channel; the station searches
            // around it.
            AccessPoint::Running(_) => Upstream::Searching {
                since: now,
                last: None,
            },
            // Alone on the port, the station reconnects its own way.
            AccessPoint::Stopped(_) | AccessPoint::Starting(_) | AccessPoint::Stopping(_) => {
                Upstream::None
            }
        };
    }

    /// The station has no link any more, and searches for none.
    pub(super) fn link_ended(&mut self) {
        match self.upstream {
            Upstream::Connected(_) | Upstream::Leaving { .. } | Upstream::Goes { .. } => {
                self.upstream = Upstream::None;
            }
            Upstream::None | Upstream::Searching { .. } => {}
        }
    }

    /// When the [`UpstreamLossPolicy`] acts on the upstream lost while the
    /// access point runs: `policy.after` the loss, or after a scan that
    /// found none. `None` while the upstream is not searched for.
    pub fn upstream_loss_due(&self, policy: UpstreamLossPolicy) -> Option<Instant> {
        match (self.upstream, self.access_point) {
            (Upstream::Searching { since, .. }, AccessPoint::Running(_)) => {
                Some(since.saturating_add(policy.after))
            }
            _ => None,
        }
    }

    /// The station asks for a channel at `now`. Once the [`UpstreamLossPolicy`]'s
    /// action is due the access point stops for it, and the station, alone
    /// on the port, scans for the upstream. Report
    /// the outcome: [`Self::station_connected`] when it joined,
    /// [`Self::station_without_link`] when it did not.
    pub fn upstream_rescan(
        &mut self,
        now: Instant,
        policy: UpstreamLossPolicy,
    ) -> Option<CoordinatorAction<C>> {
        if self.upstream_loss_due(policy).is_none_or(|due| now < due) {
            return None;
        }
        if self.stop_access_point() {
            Some(CoordinatorAction::StopAccessPoint)
        } else {
            None
        }
    }

    /// The station has no link at `now` and seeks none: its connect came to
    /// nothing, or its link is over. An access point that gave way to it goes
    /// back to its channel, and the loss counts again from `now`.
    pub fn station_without_link(&mut self, now: Instant) -> Option<CoordinatorAction<C>> {
        let home = match &mut self.access_point {
            AccessPoint::Stopped(home) | AccessPoint::Stopping(home) => home,
            AccessPoint::Starting(_) | AccessPoint::Running(_) => {
                return None;
            }
        };
        *home = home.awaited(now);
        let way = home.way();
        if let Upstream::Searching { since, last } = &mut self.upstream {
            (*since, *last) = (now, None);
        }
        way
    }

    /// Start the wanted access point on the upstream's channel.
    fn start_if_wanted(&mut self) -> Option<CoordinatorAction<C>> {
        let Upstream::Connected(channel) = self.upstream else {
            return None;
        };
        if !self.wanted || !matches!(self.access_point, AccessPoint::Stopped(_)) {
            return None;
        }
        self.access_point = AccessPoint::Starting(channel);
        Some(CoordinatorAction::StartAccessPoint { channel })
    }
}

#[cfg(test)]
mod tests;
