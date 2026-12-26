#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_untyped))]

//! Wi-Fi virtual-interface topology and shared-channel arbitration.
//!
//! [`configuration`] validates the requested station, access-point and
//! monitor topology against backend capabilities. [`interface`] defines VIF
//! identities and their bindings to a radio's channel context.
//!
//! Only the arbiter says when the radio changes its channel. It orders one move at a time
//! ([`MoveOrder`]) and has its end back ([`Arbiter::moved`]); how the radio goes, behind a gate that
//! shuts and through its retunes, is the level's below. The station asks for a channel and holds the
//! [`Lease`] it is answered with; the access point tells its schedule and follows its commands.
//!
//! - **The answer is a return value.** [`Arbiter::request`] answers in the same step, with a lease or
//!   a refusal, so no request goes unanswered. Only a lease's start is later.
//! - **One lease at a time, by type.** A request takes the station's [`LeasePlace`], which comes back
//!   with the lease's end or cancellation. [`StationNotice`]s name the lease, and every lease ends in
//!   exactly one of [`StationNotice::LeaseEnded`] and [`StationNotice::LeaseCancelled`].
//! - **A lease is one of two kinds.** For a *stay* the port goes there and remains, also behind the
//!   lease's end: a station alone, or one on the channel where the port is. For an *absence* the port
//!   goes and comes home by itself, at a time that is part of the order: a station beside an access
//!   point, away from its channel.
//! - **A connected station's absence** takes its own token, the [`AbsencePlace`], and names the running
//!   primary lease ([`Arbiter::request_absence`]). It begins a preparation window later, in which the
//!   station tells its access point that it leaves, and is ordered only behind [`Arbiter::ready`]; one
//!   that is not ready at its start is cancelled ([`CancelReason::NotReady`]).
//! - **What starts a lease.** A stay starts as the port is there. An absence starts as it is ordered,
//!   since nothing comes back before it is over: what the station gives for its channel from then on
//!   goes there.
//! - **An absence ends by its time**, and nothing calls it home before. A lease that is given back or
//!   cancelled in the middle of one ends as the port is home.
//! - **A move is ordered when it is due**, a lead of the policy's before it begins, and not when it is
//!   known: there is one permit of the run, and while a move waits nothing else is asked of the radio.
//! - **A lease that did not begin is cancelled as the port moves for both** ([`CancelReason::Switch`]),
//!   and so is an absence that would reach into such a move.
//! - **The upstream** (the access point the station is connected to) is the [`coordinator`]'s: the
//!   station reports its switch announcements, its loss and where it found it again
//!   ([`UpstreamFact`]); the arbiter has the access point announce the switch, moves the port when the
//!   access point says that it switches ([`AccessPointFact::Switches`]), stops and starts the access
//!   point, and tells the station where the port went ([`StationNotice::Moved`]) or that it must leave.
//! - **A join elsewhere** beside a running access point follows the [`ApFollowPolicy`]: the access point
//!   announces its move to the station's channel and the join's lease starts with the move; one it may
//!   not serve stops it, or refuses the join ([`Refusal::Unservable`]). The announced move is never
//!   withdrawn. Within the follow interval of its last such move, a join elsewhere is refused with the
//!   moment to retry ([`Refusal::TooSoon`]); the interval doubles after each failed join that followed a
//!   move, up to [`ApFollowPolicy::max_follow_interval`].
//! - **It stays in its place through every end**, of a move and of a run. A run's end
//!   ([`Arbiter::ends`]) cancels each lease and gives its place back, and the next one begins as the
//!   first ([`Arbiter::begins`]).
//!
//! # Compile-fail tests
//!
//! No caller makes a lease place, so no station holds two leases:
//!
//! ```compile_fail,E0451
//! let _ = oer_protocols_ieee80211_core_arbiter::LeasePlace::<oer_protocols_radio_contracts_installation::Root<oer_protocols_radio_contracts_installation::LocalId<'static>>> {
//!     private: core::marker::PhantomData,
//! };
//! ```

#[cfg(test)]
extern crate std;

pub mod channel;
pub mod configuration;
pub mod coordinator;
pub mod interface;

mod working;

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ArbiterAuthority, Ieee80211Capabilities, SupportedChannel,
};
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;
use oer_protocols_radio_contracts_installation::{PoolPath, Root};

use coordinator::{ApFollowPolicy, ApSchedule, ApSearchPolicy, UpstreamLossPolicy};
use working::{Owed, Working};

type Brand<'id, Path> = PhantomData<fn(&'id (), Path) -> (&'id (), Path)>;

/// The name of one lease.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LeaseId<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
>(u64, Brand<'id, Path>);

/// The station's right to hold one lease: a request takes it, and the
/// lease's end or cancellation gives it back. Only the arbiter makes one.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "retain the sole place for the station's next channel request"]
pub struct LeasePlace<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    private: Brand<'id, Path>,
}

/// The connected station's right to one absence from its primary lease's
/// channel: [`Arbiter::request_absence`] takes it, and the absence's end or
/// cancellation gives it back. Only the arbiter makes one.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "retain the sole place for the station's next absence request"]
pub struct AbsencePlace<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    private: Brand<'id, Path>,
}

/// Both places of a station whose run ended ([`StationPlaceReturns::whole`]): a restart cannot
/// accept one of them alone.
#[must_use = "move both places into the restarted station"]
pub struct StationPlaces<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    lease: LeasePlace<'id, Path>,
    absence: AbsencePlace<'id, Path>,
}

impl<'id, Path: PoolPath> StationPlaces<'id, Path> {
    pub fn into_parts(self) -> (LeasePlace<'id, Path>, AbsencePlace<'id, Path>) {
        (self.lease, self.absence)
    }
}

/// The places that were idle as the station stopped, and then those of the leases that the run's end
/// cancelled.
#[must_use = "it holds the station's places"]
pub struct StationPlaceReturns<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    lease: Option<LeasePlace<'id, Path>>,
    absence: Option<AbsencePlace<'id, Path>>,
}

impl<'id, Path: PoolPath> StationPlaceReturns<'id, Path> {
    pub fn new(
        lease: Option<LeasePlace<'id, Path>>,
        absence: Option<AbsencePlace<'id, Path>>,
    ) -> Self {
        Self { lease, absence }
    }

    /// Both places, for the station's next run.
    ///
    /// # Errors
    ///
    /// The same: one did not come back yet.
    pub fn whole(self) -> Result<StationPlaces<'id, Path>, Self> {
        match self {
            Self {
                lease: Some(lease),
                absence: Some(absence),
            } => Ok(StationPlaces { lease, absence }),
            places => Err(places),
        }
    }

    /// The installation has exactly one place of each kind. These notices
    /// return owners which had left the station, so they cannot duplicate an
    /// idle place retained by the same branded collection.
    pub fn returned<K>(&mut self, notice: StationNotice<'id, K, Path>) {
        match notice {
            StationNotice::LeaseEnded(place) | StationNotice::LeaseCancelled(_, place) => {
                self.lease = Some(place);
            }
            StationNotice::AbsenceEnded(place) | StationNotice::AbsenceCancelled(_, place) => {
                self.absence = Some(place);
            }
            StationNotice::LeaseStarted(_)
            | StationNotice::AbsenceStarted(_)
            | StationNotice::Moved(_)
            | StationNotice::Leave(_) => {}
        }
    }
}

/// The port's channel, leased to the station from `from` until `until`
/// (`None`: until the station gives it back). Only the arbiter makes one,
/// and the station gives it back by value.
#[derive(Debug)]
#[must_use = "a lease goes back through `Arbiter::release`, or ends by its notice"]
pub struct Lease<
    'id,
    K,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    id: LeaseId<'id, Path>,
    channel: SupportedChannel<K>,
    from: Instant,
    until: Option<Instant>,
    back: Option<Instant>,
    access_point: Option<SupportedChannel<K>>,
}

impl<'id, K, Path: PoolPath> PartialEq for Lease<'id, K, Path> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.channel == other.channel
            && self.from == other.from
            && self.until == other.until
            && self.back == other.back
            && self.access_point == other.access_point
    }
}

impl<'id, K, Path: PoolPath> Eq for Lease<'id, K, Path> {}

impl<'id, K, Path: PoolPath> Lease<'id, K, Path> {
    /// Its name.
    pub const fn id(&self) -> LeaseId<'id, Path> {
        self.id
    }

    /// The channel it leases.
    pub const fn channel(&self) -> SupportedChannel<K> {
        self.channel
    }

    /// When it starts, at the earliest.
    pub const fn from(&self) -> Instant {
        self.from
    }

    /// The channel of the access point beside the station when the lease
    /// was granted, if one runs: a join there needs no move of it.
    pub const fn access_point(&self) -> Option<SupportedChannel<K>> {
        self.access_point
    }

    /// When it ends: the port is back on the access point's channel then;
    /// `None` until it is given back.
    pub const fn until(&self) -> Option<Instant> {
        self.until
    }

    /// When the way home begins of an absence, which is until when the station may listen there; `None`
    /// for a stay.
    pub const fn back(&self) -> Option<Instant> {
        self.back
    }
}

/// What the station wants a channel for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    /// Listen for access points for `dwell`.
    Scan {
        /// How long to listen.
        dwell: Duration,
    },
    /// Join an access point on the port's channel, and stay.
    Connect,
    /// Look for the lost upstream for `dwell`.
    Search {
        /// How long to listen.
        dwell: Duration,
    },
}

/// A station's request for a channel.
#[derive(Debug)]
pub struct ChannelRequest<K> {
    /// The channel.
    pub channel: SupportedChannel<K>,
    /// What for.
    pub purpose: Purpose,
}

/// The arbiter's answer to a connected station's absence.
#[derive(Debug)]
#[must_use = "deliver the lease or retain the returned absence place"]
pub enum AbsenceAnswer<
    'id,
    K,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    /// The absence, leased: it starts a preparation window later, once the
    /// station said [`Arbiter::ready`], and returns to the primary lease's
    /// channel.
    Lease(Lease<'id, K, Path>),
    /// No absence now; the place comes back.
    Refused(AbsenceRefusal, AbsencePlace<'id, Path>),
}

/// Why the arbiter refused an absence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AbsenceRefusal {
    /// The radio does not run.
    NoRun,
    /// This installation used every lease identity; its places still return.
    IdentityExhausted,
    /// No future beacon/absence slot fits the clock's representable range.
    ScheduleExhausted,
    /// The primary lease named is not the running one.
    NotConnected,
    /// The primary lease ends before this absence can start.
    PrimaryEnds { at: Instant },
}

/// The arbiter's answer to a request.
#[derive(Debug)]
#[must_use = "deliver the lease or retain the returned admission place"]
pub enum Answer<
    'id,
    K,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    /// The channel, leased; the arbiter keeps the place until the lease
    /// ends. A join away from the running access point's channel, which
    /// the access point follows, starts once the access point's announced
    /// move took the port there: its `from` is the expected switch. The
    /// move is never withdrawn, whether the station joins or not.
    Lease(Lease<'id, K, Path>),
    /// The station may not have the channel; the place comes back.
    Refused(Refusal, LeasePlace<'id, Path>),
}

/// Why the arbiter refused a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// The radio does not run.
    NoRun,
    /// This installation used every lease identity; its place still returns.
    IdentityExhausted,
    /// No future beacon/absence slot fits the clock's representable range.
    ScheduleExhausted,
    /// The station joins where the access point beside it may not follow,
    /// and the policy keeps the access point.
    Unservable,
    /// A join away from the running access point's channel too soon after
    /// its last move to where the station joins: the station may ask again
    /// at `retry_at` ([`ApFollowPolicy`]'s interval, doubled after each
    /// failed join that followed a move).
    TooSoon {
        /// When the access point may follow again.
        retry_at: Instant,
    },
}

/// Why the station must leave its network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaveReason {
    /// The application stopped the service normally.
    Stopped,
    /// The upstream moved where the access point may not follow, and the
    /// policy keeps the access point.
    Unservable,
    /// The upstream moves to another band. A link does not outlive its band: its rates, its
    /// slot and its protection were derived of that one. The station joins anew.
    AnotherBand,
    /// The run ended by itself: the port needed a stop, or a retune failed.
    PortFailed,
    /// The upstream moved and the radio did not go with it.
    NotMoved,
}

/// Why a lease ended without its own end.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CancelReason {
    /// The application stopped the service normally.
    Stopped,
    /// The station was not ready at the lease's start.
    NotReady,
    /// The station gave it back before its start.
    Released,
    /// The upstream announced a switch.
    Switch,
    /// The upstream was lost.
    UpstreamLost,
    /// The access point stopped.
    AccessPointStopped,
    /// An access point runs by now, so the port does not go away to stay.
    AccessPointRuns,
    /// The move onto the lease's channel did not begin: the port is where it was.
    NotMoved,
    /// Its start came too late for the shortest listening.
    Late,
    /// The access point did not complete its announced move within one
    /// beacon interval of the promised switch instant.
    SwitchTimeout,
    /// The run ended by itself.
    PortFailed,
}

/// What the arbiter tells the station.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "deliver the notice and return any admission place to the station"]
pub enum StationNotice<
    'id,
    K,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    /// The lease started: the port runs on its channel, or the absence for it is ordered.
    LeaseStarted(LeaseId<'id, Path>),
    /// The lease ended; the place comes back. A stay's port is where it was.
    LeaseEnded(LeasePlace<'id, Path>),
    /// The lease ended without its own end; the place comes back.
    LeaseCancelled(CancelReason, LeasePlace<'id, Path>),
    /// The absence started: it is ordered, and what is given for its channel goes there.
    AbsenceStarted(LeaseId<'id, Path>),
    /// The absence ended: the port is back on the primary lease's channel;
    /// the place comes back.
    AbsenceEnded(AbsencePlace<'id, Path>),
    /// The absence ended without its own end; the place comes back.
    AbsenceCancelled(CancelReason, AbsencePlace<'id, Path>),
    /// The port moved without the station's request, inside its link's band
    /// ([`LeaveReason::AnotherBand`]). A station that holds
    /// its primary lease exchanges it for one on the new channel
    /// ([`Arbiter::exchange`]).
    Moved(SupportedChannel<K>),
    /// The station must leave its network.
    Leave(LeaveReason),
}

/// What the arbiter tells the access point.
/// Semantic AP transmission policy reported to the application.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SwitchMode {
    Continue,
    StopTransmitting,
}
impl From<ChannelSwitchMode> for SwitchMode {
    fn from(value: ChannelSwitchMode) -> Self {
        match value {
            ChannelSwitchMode::Continue => Self::Continue,
            ChannelSwitchMode::StopTransmitting => Self::StopTransmitting,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessPointCommand<K> {
    /// Announce a switch to `target` in the next `count` beacons.
    AnnounceSwitch {
        /// The channel.
        target: SupportedChannel<K>,
        /// What its peers do until the switch.
        mode: SwitchMode,
        /// The beacons left.
        count: u8,
    },
    /// Start on the channel.
    Start(SupportedChannel<K>),
    /// Stop: release the peers and close the BSS.
    Stop,
}

/// The access point's facts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessPointFact<K> {
    /// It runs on `channel`, its next TBTT at `next_tbtt`, one every
    /// `beacon_interval`; repeated at each TBTT.
    Running {
        /// Its channel.
        channel: SupportedChannel<K>,
        /// Its next TBTT.
        next_tbtt: Instant,
        /// Its beacon interval.
        beacon_interval: BeaconInterval,
    },
    /// It stopped.
    Stopped,
    /// It announced a switch, and says nothing on its channel from `at` on.
    Switches {
        target: SupportedChannel<K>,
        at: Instant,
    },
}

/// What the station reports of its upstream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpstreamFact<K> {
    /// It joined its upstream on the channel.
    Connected(SupportedChannel<K>),
    /// Its upstream announced a switch to `target` at `at`.
    SwitchAnnounced {
        /// The channel.
        target: SupportedChannel<K>,
        /// What the station does until the switch.
        mode: ChannelSwitchMode,
        /// When the upstream switches.
        at: Instant,
    },
    /// It lost its upstream without an announcement.
    Lost,
    /// It heard its lost upstream on the channel.
    Found(SupportedChannel<K>),
    /// Joining the rediscovered upstream failed. Resume the original
    /// search and loss deadline; the join did not start a new loss period.
    JoinFailed,
    /// Its scan, alone on the port, found no upstream.
    NotFound,
}

/// A move of the radio, one at a time: the next is ordered behind the end of the last.
#[derive(Debug, Eq, PartialEq)]
pub enum MoveOrder<K> {
    /// To this channel, from `from` on, and to stay there. No BSS of ours runs.
    Home {
        to: SupportedChannel<K>,
        from: Instant,
    },
    /// With our BSS, which announced this switch.
    Bss {
        to: SupportedChannel<K>,
        at: Instant,
    },
    /// To this channel for the station alone, and home again: it begins between `from` and `latest`,
    /// and the way home begins at `back`.
    Absence {
        to: SupportedChannel<K>,
        from: Instant,
        latest: Instant,
        back: Instant,
    },
}

/// What a move came to in a run that goes on. One that ended the run is told by
/// [`Arbiter::ends`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MoveDone {
    /// The port stands where the move ends, an absence's at home.
    Moved,
    /// The port never left.
    NotBegun,
}

/// One action of the arbiter.
#[derive(Debug)]
#[must_use = "perform the action"]
pub enum ArbiterAction<
    'id,
    K,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    /// Tell the station.
    Station(StationNotice<'id, K, Path>),
    /// Tell the access point.
    AccessPoint(AccessPointCommand<K>),
    /// Order this of the radio. [`Arbiter::moved`] or [`Arbiter::ends`] answers it.
    Move(MoveOrder<K>),
}

/// The arbiter's policy.
#[derive(Clone, Copy, Debug)]
pub struct ArbiterPolicy {
    /// The window a station that announces its absence has to tell its
    /// access point.
    pub preparation: Duration,
    /// How long after the access point's TBTT an absence starts.
    pub guard: Duration,
    /// The longest absence from the access point's channel, both ways included.
    pub absence: Duration,
    /// What is set aside, at each end of an absence, for what is on the air as the gate closes. A
    /// chain that lasts longer takes from the listening, and its absence is over at its time all the
    /// same.
    pub quiet: Duration,
    /// The longest retune of the port.
    pub retune: Duration,
    /// How long before its beginning a move is ordered: the time that the radio's level needs to have
    /// it. A halt waits for a move at the most, so for this and the longest absence.
    pub lead: Duration,
    /// The shortest listening worth an absence.
    pub min_listen: Duration,
    /// How the access point follows its upstream.
    pub follow: ApFollowPolicy,
    /// How the search for a lost upstream spaces its absences.
    pub search: ApSearchPolicy,
    /// When the pair gives up waiting for a lost upstream.
    pub loss: UpstreamLossPolicy,
}

impl ArbiterPolicy {
    /// The same, checked.
    ///
    /// # Errors
    ///
    /// The follow interval's bounds are inverted, or an absence has no room for its two ways, the
    /// shortest listening and a lead's worth of delay at its beginning.
    pub fn checked(self) -> Result<CheckedArbiterPolicy, ArbiterPolicyError> {
        if self.follow.min_follow_interval > self.follow.max_follow_interval {
            return Err(ArbiterPolicyError::FollowIntervalOrder);
        }
        let needed = self
            .quiet
            .checked_add(self.retune)
            .and_then(|one| one.checked_mul(2))
            .and_then(|ways| ways.checked_add(self.min_listen))
            .and_then(|used| used.checked_add(self.lead))
            .ok_or(ArbiterPolicyError::AbsenceBudgetOverflow)?;
        if needed > self.absence {
            return Err(ArbiterPolicyError::AbsenceTooShort { needed });
        }
        Ok(CheckedArbiterPolicy(self))
    }

    /// A 10 ms preparation, absences 2 ms after the TBTT, at most 30 ms with their two ways of at most
    /// 2 ms a retune, at least 5 ms of listening, a lead of 2 ms, and the coordinator's default
    /// policies.
    pub const DEFAULT: Self = Self {
        preparation: Duration::from_millis(10),
        guard: Duration::from_millis(2),
        absence: Duration::from_millis(30),
        // The longest PPDU is 5.484 ms (IEEE Std 802.11-2024, Table 27-61, aPPDUMaxTime), and
        // its answer follows.
        quiet: Duration::from_micros(5_500),
        retune: Duration::from_millis(2),
        lead: Duration::from_millis(2),
        min_listen: Duration::from_millis(5),
        follow: ApFollowPolicy::DEFAULT,
        search: ApSearchPolicy::DEFAULT,
        loss: UpstreamLossPolicy::DEFAULT,
    };

    /// What one way of an absence takes: the gate's closing and a retune.
    const fn way(&self) -> Duration {
        self.quiet.saturating_add(self.retune)
    }
}

/// An arbiter policy whose times fit together.
#[derive(Clone, Copy, Debug)]
pub struct CheckedArbiterPolicy(ArbiterPolicy);

/// A policy rejected before constructing any arbiter or lease places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArbiterPolicyError {
    /// The minimum follow interval exceeds its ceiling.
    FollowIntervalOrder,
    /// What an absence needs does not fit time.
    AbsenceBudgetOverflow,
    /// The absence has no room for both ways, the shortest listening and a lead.
    AbsenceTooShort { needed: Duration },
}

/// Why a run ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArbiterEnd {
    /// The application stopped the service.
    Stopped,
    /// The port needed a stop, or a retune failed.
    PortFailed,
}

/// The arbiter. It is built in its place, and stays there through the runs of its installation.
pub struct Arbiter<
    'id,
    K,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    policy: ArbiterPolicy,
    /// The next lease's name; `None` once all are used.
    next_id: Option<u64>,
    owed: Owed<K>,
    leases: working::Leases<'id, K, Path>,
    run: Run<K>,
}

/// Whether the radio runs, as the arbiter was told.
enum Run<K> {
    Off,
    On(Working<K>),
}

impl<'id, K: Ieee80211Capabilities, Path: PoolPath> Arbiter<'id, K, Path> {
    /// The arbiter of a radio that does not run yet, written into `place`, and the station's places
    /// for its primary lease and its absence.
    pub fn place<'p>(
        place: &'p mut MaybeUninit<Self>,
        CheckedArbiterPolicy(policy): CheckedArbiterPolicy,
        _authority: ArbiterAuthority<'id, Path>,
    ) -> (&'p mut Self, LeasePlace<'id, Path>, AbsencePlace<'id, Path>) {
        let arbiter = place.write(Self {
            policy,
            next_id: Some(0),
            owed: Owed::NOTHING,
            leases: working::Leases::FREE,
            run: Run::Off,
        });
        (
            arbiter,
            LeasePlace {
                private: PhantomData,
            },
            AbsencePlace {
                private: PhantomData,
            },
        )
    }

    /// The radio runs, on `channel`, and stands there. A run is as the first: nothing of the last one
    /// is left but what it owes yet.
    pub fn begins(&mut self, channel: SupportedChannel<K>) {
        self.ends(ArbiterEnd::PortFailed);
        self.run = Run::On(Working::new(self.policy.follow, channel));
    }

    /// The run is over: every lease ends, the access point stops if it was to run, and the station is
    /// to leave. A move that was ordered has no other end than this.
    pub fn ends(&mut self, end: ArbiterEnd) {
        let Run::On(run) = &mut self.run else {
            return;
        };
        let (cancel, leave) = match end {
            ArbiterEnd::Stopped => (CancelReason::Stopped, LeaveReason::Stopped),
            ArbiterEnd::PortFailed => (CancelReason::PortFailed, LeaveReason::PortFailed),
        };
        let ends = self.leases.run_ends(cancel);
        run.follow_ends(ends);
        run.stop_access_point(&mut self.owed);
        self.owed.leave(leave);
        self.run = Run::Off;
    }

    /// The channel that the port stands on, or comes home to from an absence; `None` without a run.
    pub fn channel(&self) -> Option<SupportedChannel<K>> {
        match &self.run {
            Run::On(run) => Some(run.home()),
            Run::Off => None,
        }
    }

    /// The composition wants the access point to run, in this run of the radio.
    pub fn want_access_point(&mut self) {
        if let Run::On(run) = &mut self.run {
            run.want_access_point(&mut self.leases, &mut self.owed);
        }
    }

    /// The access point's fact.
    pub fn access_point(&mut self, fact: AccessPointFact<K>) {
        if let Run::On(run) = &mut self.run {
            run.access_point(fact, &mut self.leases, &mut self.owed);
        }
    }

    /// The station's fact about its upstream at `now`.
    pub fn upstream(&mut self, now: Instant, fact: UpstreamFact<K>) {
        if let Run::On(run) = &mut self.run {
            run.upstream(now, fact, &mut self.leases, &mut self.owed);
        }
    }

    /// The move that was ordered ended, and the run goes on.
    pub fn moved(&mut self, done: MoveDone) {
        if let Run::On(run) = &mut self.run {
            run.moved(done, &mut self.leases, &mut self.owed);
        }
    }

    /// Answer the station's request for its primary lease at `now`, in
    /// this step; the request takes the station's place.
    pub fn request(
        &mut self,
        now: Instant,
        request: ChannelRequest<K>,
        place: LeasePlace<'id, Path>,
    ) -> Answer<'id, K, Path> {
        let Run::On(run) = &mut self.run else {
            return Answer::Refused(Refusal::NoRun, place);
        };
        let Some(number) = self.next_id else {
            return Answer::Refused(Refusal::IdentityExhausted, place);
        };
        match run.grants(now, &request, &self.policy, &mut self.owed) {
            Ok(at) => {
                self.next_id = number.checked_add(1);
                let id = LeaseId(number, PhantomData);
                let lease = at.lease(id, request.channel, run.beside());
                self.leases.primary = working::Primary::Leased(id, request.channel, place, at);
                Answer::Lease(lease)
            }
            Err(refusal) => Answer::Refused(refusal, place),
        }
    }

    /// Answer the connected station's request for an absence from its
    /// running primary lease `home`, at `now`, in this step.
    pub fn request_absence(
        &mut self,
        now: Instant,
        request: ChannelRequest<K>,
        home: &Lease<'id, K, Path>,
        place: AbsencePlace<'id, Path>,
    ) -> AbsenceAnswer<'id, K, Path> {
        let Run::On(run) = &mut self.run else {
            return AbsenceAnswer::Refused(AbsenceRefusal::NoRun, place);
        };
        let Some(ends) = self.leases.runs_as(home.id) else {
            return AbsenceAnswer::Refused(AbsenceRefusal::NotConnected, place);
        };
        let Some(number) = self.next_id else {
            return AbsenceAnswer::Refused(AbsenceRefusal::IdentityExhausted, place);
        };
        match run.absence(now, request.purpose, ends, &self.policy) {
            Ok(span) => {
                self.next_id = number.checked_add(1);
                let id = LeaseId(number, PhantomData);
                self.leases.absence = working::Absence::Leased(
                    id,
                    request.channel,
                    place,
                    span,
                    working::AwayAt::NotReady,
                );
                AbsenceAnswer::Lease(span.lease(id, request.channel, run.beside()))
            }
            Err(refusal) => AbsenceAnswer::Refused(refusal, place),
        }
    }

    /// Exchange the primary lease `old`, after a [`StationNotice::Moved`],
    /// for the lease of the channel the port moved to, under a new name:
    /// the old lease goes by value, so the station never holds two.
    ///
    /// # Errors
    ///
    /// The same lease: it is not the moved primary one, or no fresh name is left.
    pub fn exchange(
        &mut self,
        old: Lease<'id, K, Path>,
    ) -> Result<Lease<'id, K, Path>, Lease<'id, K, Path>> {
        let (Run::On(run), Some(number)) = (&self.run, self.next_id) else {
            return Err(old);
        };
        let working::Primary::Leased(id, channel, _, at) = &mut self.leases.primary else {
            return Err(old);
        };
        if *id != old.id || *channel == old.channel {
            return Err(old);
        }
        self.next_id = number.checked_add(1);
        *id = LeaseId(number, PhantomData);
        Ok(at.lease(*id, *channel, run.beside()))
    }

    /// The station is ready for its absence `lease`: its access point heard that it leaves. A station
    /// whose access point did not hear it gives the lease back instead.
    pub fn ready(&mut self, lease: LeaseId<'id, Path>) {
        if let working::Absence::Leased(id, _, _, _, at @ working::AwayAt::NotReady) =
            &mut self.leases.absence
            && *id == lease
        {
            *at = working::AwayAt::Ready;
        }
    }

    /// The station gives `lease` back, its primary lease or its absence. One that did not start is
    /// cancelled, and one that did ends: an absence as the port is home, and the primary lease behind
    /// its absence.
    pub fn release(&mut self, lease: Lease<'id, K, Path>) {
        if let (Some(_), Run::On(run)) = (self.leases.runs_as(lease.id), &mut self.run) {
            run.link_ends();
        }
        let ends = self.leases.release(lease.id);
        if let Run::On(run) = &mut self.run {
            run.follow_ends(ends);
        }
    }

    /// The next action at `now`, if any. The owner takes every action before it waits again.
    #[must_use = "perform the action before waiting"]
    pub fn poll_action(&mut self, now: Instant) -> Option<ArbiterAction<'id, K, Path>> {
        if let Some(action) = self.poll_notice() {
            return Some(action);
        }
        let Run::On(run) = &mut self.run else {
            return None;
        };
        if let Some(order) = run.plan(now, &self.policy, &mut self.leases, &mut self.owed) {
            return Some(ArbiterAction::Move(order));
        }
        self.poll_notice()
    }

    /// The next thing owed: the access point's commands, then the station's notices, starts before
    /// ends and the absence's before the primary lease's. The station is told to leave once it has its
    /// absence's place.
    fn poll_notice(&mut self) -> Option<ArbiterAction<'id, K, Path>> {
        let away = match &self.run {
            Run::On(run) => run.is_out(),
            Run::Off => false,
        };
        // A BSS starts where the port stands.
        if !(away && self.owed.access_point.starts_next())
            && let Some(command) = self.owed.access_point.next()
        {
            return Some(ArbiterAction::AccessPoint(command));
        }
        self.leases
            .notice()
            .or_else(|| match self.leases.absence {
                working::Absence::Free => self.owed.leaves(),
                working::Absence::Leased(..) | working::Absence::Ended(..) => None,
            })
            .map(ArbiterAction::Station)
    }

    /// When the arbiter next needs [`Self::poll_action`], even without an
    /// input. While a move is out its end is waited for.
    #[must_use = "arm the timer for the returned deadline"]
    pub fn poll_deadline(&self) -> Option<Instant> {
        match &self.run {
            Run::On(run) => run.deadline(&self.policy, &self.leases),
            Run::Off => None,
        }
    }
}

/// The first absence slot that starts at or after `earliest`: the guard
/// after one of the schedule's TBTTs.
fn slot<K>(schedule: ApSchedule<K>, earliest: Instant, guard: Duration) -> Option<Instant> {
    let first = schedule.next_tbtt.checked_add(guard)?;
    if earliest <= first {
        return Some(first);
    }
    let interval = schedule.beacon_interval;
    let steps = interval.covering(earliest.checked_duration_since(first)?);
    first.checked_add(interval.span().checked_mul(steps)?)
}

#[cfg(test)]
mod tests;
