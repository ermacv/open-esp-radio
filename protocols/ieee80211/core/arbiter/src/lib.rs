#![no_std]
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::let_underscore_untyped))]

//! The channel that a station and an access point share: who has the radio where, and when.
//!
//! Only the arbiter says when the radio changes its channel. It orders one move at a time
//! ([`MoveOrder`]) and has its end back ([`Arbiter::moved`]); how the radio goes, behind a gate that
//! shuts and through its retunes, is the level's below. The station asks for a channel and holds the
//! lease it is answered with; the access point tells its schedule and follows its commands.
//!
//! - **The answer is a return value.** The station asks in the same step, and has a lease or a
//!   refusal with its place. Only a lease's start is later.
//! - **Three kinds of lease**, each with the calls that are its own: a [`Visit`] listens on a channel
//!   and ends by itself, a [`Stay`] is a connection's and ends as it is given back or with the run, and
//!   an [`Absence`] is one from a stay.
//! - **One lease at a time, by type.** A visit and a stay take the station's [`LeasePlace`], which
//!   comes back with the lease's end or cancellation: every lease ends in exactly one of
//!   [`StationNotice::LeaseEnded`] and [`StationNotice::LeaseCancelled`]. So a notice needs no name of
//!   the lease that it is of.
//! - **The port goes to remain, or comes home by itself.** For a station alone, or one on the channel
//!   where the port is, it goes there and remains, also behind the lease's end. For a visit beside an
//!   access point, away from its channel, it comes home at a time that is part of the order.
//! - **A connected station's absence** takes its own token, the [`AbsencePlace`], and is of the stay
//!   that runs ([`Arbiter::absence`]). It begins a preparation window later, in which the
//!   station tells its access point that it leaves, and is ordered only behind [`Arbiter::ready`]; one
//!   that is not ready at its start is cancelled ([`CancelReason::NotReady`]).
//! - **What starts a lease.** One for which the port remains starts as it is there. One from which it comes
//!   home starts as it is ordered,
//!   since nothing comes back before it is over: what the station gives for its channel from then on
//!   goes there.
//! - **A visit's listening is counted from its start.** What it waited for takes nothing of it.
//! - **What is out ends by its time**, and nothing calls it home before. A lease that is given back or
//!   cancelled in the middle of one ends as the port is home.
//! - **A move is ordered when it is due**, a lead of the policy's before it begins, and not when it is
//!   known: there is one permit of the run, and while a move waits nothing else is asked of the radio.
//! - **A lease that did not begin is cancelled as the port moves for both** ([`CancelReason::Switch`]),
//!   and so is an absence that would reach into such a move.
//! - **The upstream** (the access point the station is connected to) is the [`coordinator`]'s: the
//!   station reports its switch announcements, its loss and that a connect found nothing
//!   ([`UpstreamFact`]); the arbiter has the access point announce the switch, moves the port when the
//!   access point says that it switches ([`AccessPointFact::Switches`]), stops and starts the access
//!   point, and tells the station where the port went ([`StationNotice::Moved`]) or that it must leave.
//!   A stay goes along with the port and remains the same lease.
//! - **A join elsewhere** beside a running access point follows the [`ApFollowPolicy`]: the access point
//!   announces its move to the station's channel and the join's lease starts with the move. It may be
//!   wherever the station joins: an instance with both has one list of channels, of [`BssChannel`]s,
//!   and one with a station alone starts no access point. The announced move is never withdrawn. Within the follow interval of its last such move, a join elsewhere is refused with the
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

pub mod coordinator;

mod working;

use core::marker::PhantomData;
use core::mem::MaybeUninit;

use oer_portable_time_values::{Duration, Instant, Monotonic};
use oer_protocols_ieee80211_contracts_lower_mac::{
    ArbiterAuthority, BssChannel, Ieee80211Capabilities, InstanceChannel, StationChannel,
};
use oer_protocols_ieee80211_wire::channel_switch::ChannelSwitchMode;
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;
use oer_protocols_radio_contracts_installation::{PoolPath, Root};

use coordinator::{ApFollowPolicy, ApSchedule, ApSearchPolicy, UpstreamLossPolicy};
use working::{Owed, Working};

type Brand<'id, Path> = PhantomData<fn(&'id (), Path) -> (&'id (), Path)>;

/// The name of one lease, which keeps one that ended from giving a newer one back. It counts on and
/// begins again behind 2^64 leases.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LeaseId<'id, Path>(u64, Brand<'id, Path>);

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
/// channel: [`Arbiter::absence`] takes it, and the absence's end or
/// cancellation gives it back. Only the arbiter makes one.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "retain the sole place for the station's next absence request"]
pub struct AbsencePlace<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    private: Brand<'id, Path>,
}

/// Both places of a station.
#[must_use = "the station holds both"]
pub struct StationPlaces<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    pub lease: LeasePlace<'id, Path>,
    pub absence: AbsencePlace<'id, Path>,
}

/// A lease of a channel to listen on, and no longer. It ends by itself, or as it is given back.
#[derive(Debug)]
#[must_use = "it goes back through `Arbiter::visited`, or ends by its notice"]
pub struct Visit<
    'id,
    C,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    id: LeaseId<'id, Path>,
    back: Option<Instant>,
    access_point: Option<C>,
}

impl<C: InstanceChannel, Path: PoolPath> Visit<'_, C, Path> {
    /// When the port begins its way home, which is until when the station may listen there; `None`
    /// where the port remains.
    pub const fn back(&self) -> Option<Instant> {
        self.back
    }

    /// The channel of the access point beside the station as the lease was granted, if one runs: a join
    /// there needs no move of it.
    pub const fn access_point(&self) -> Option<C> {
        self.access_point
    }
}

/// The lease of a connection's channel, from its join on. It has no end of its own: it ends as it is
/// given back, or with the run. Where the port moves inside the link's band it goes along
/// ([`StationNotice::Moved`]).
#[derive(Debug)]
#[must_use = "it goes back through `Arbiter::leave`, or ends by its notice"]
pub struct Stay<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    id: LeaseId<'id, Path>,
    from: Instant,
}

impl<Path: PoolPath> Stay<'_, Path> {
    /// When it starts, at the earliest.
    pub const fn from(&self) -> Instant {
        self.from
    }
}

/// The lease of another channel for a while, away from a [`Stay`]'s.
#[derive(Debug)]
#[must_use = "it goes back through `Arbiter::stays`, or ends by its notice"]
pub struct Absence<
    'id,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    id: LeaseId<'id, Path>,
    from: Instant,
    until: Instant,
    back: Instant,
}

impl<Path: PoolPath> Absence<'_, Path> {
    /// When it starts.
    pub const fn from(&self) -> Instant {
        self.from
    }

    /// When the port is home.
    pub const fn until(&self) -> Instant {
        self.until
    }

    /// When the way home begins, which is until when the station may listen there.
    pub const fn back(&self) -> Instant {
        self.back
    }
}

/// The radio does not run: the station was not told yet that the run ended, or none began. If one ended,
/// its notices follow; else the next run is waited for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NoRun;

/// The stay does not run now, and its next notice says why: it did not start yet
/// ([`StationNotice::LeaseStarted`] or [`StationNotice::LeaseCancelled`] follows), or it ended with the
/// run and the station was not told yet ([`StationNotice::LeaseCancelled`] follows).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NotThere;

/// Why the arbiter refused a join.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    /// [`NoRun`].
    NoRun,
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

/// What a sleep of the radio came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SleepEnd {
    /// It slept, and hears again since `open`.
    Slept { open: Instant },
    /// RF stayed open: somebody waited for the air, or what the port moves for came first; or the run is over.
    NotBegun,
}

/// Why the radio does not sleep now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InTheWay {
    /// The stay does not run now, or was given back.
    NotThere,
    /// An access point of ours runs, or is on its way up or down. Its clients send as they like.
    AccessPoint,
    /// The port moves, or is to.
    Move,
    /// It would be over before RF is closed.
    TooShort,
}

/// What the arbiter tells the station.
#[derive(Debug, Eq, PartialEq)]
#[must_use = "deliver the notice and return any admission place to the station"]
pub enum StationNotice<
    'id,
    C,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    /// The lease started: the port runs on its channel, or the absence for it is ordered.
    LeaseStarted,
    /// The lease ended; the place comes back. A stay's port is where it was.
    LeaseEnded(LeasePlace<'id, Path>),
    /// The lease ended without its own end; the place comes back.
    LeaseCancelled(CancelReason, LeasePlace<'id, Path>),
    /// The absence started: it is ordered, and what is given for its channel goes there.
    AbsenceStarted,
    /// The absence ended: the port is back on the primary lease's channel;
    /// the place comes back.
    AbsenceEnded(AbsencePlace<'id, Path>),
    /// The absence ended without its own end; the place comes back.
    AbsenceCancelled(CancelReason, AbsencePlace<'id, Path>),
    /// The radio's sleep ended, or came to nothing; the place comes back. The radio hears on the stay's channel, unless the
    /// run is over.
    SleepEnded(SleepEnd, AbsencePlace<'id, Path>),
    /// The port moved without the station's request, inside its link's band
    /// ([`LeaveReason::AnotherBand`]), and stands on this channel. The stay goes along. It is the channel
    /// of the last notice where the port went there and back.
    Moved(C),
    /// The station must leave its network.
    Leave(LeaveReason),
}

/// What the arbiter tells the access point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessPointCommand<C> {
    /// Switch to `target` at the first target time that is not before `at`, and say so in each
    /// beacon until then. [`AccessPointFact::Switches`] or [`AccessPointFact::TooLate`] answers it.
    Switch {
        target: C,
        /// What its peers do until the switch.
        mode: ChannelSwitchMode,
        at: Instant,
    },
    /// Start on the channel, with a beacon each [`Arbiter::beacon_interval`].
    Start(C),
    /// Stop: release the peers and close the BSS.
    Stop,
}

/// The access point's facts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccessPointFact<C> {
    /// It runs where the port stands, its next TBTT at `next_tbtt`, one every interval that the
    /// instance's policy names; repeated at each TBTT.
    Running {
        /// Its next TBTT.
        next_tbtt: Instant,
    },
    /// It stopped.
    Stopped,
    /// It announced a switch, and says nothing on its channel from `at` on.
    Switches { target: C, at: Instant },
    /// No beacon was left to announce the switch that it was told of.
    TooLate,
}

/// What the station reports of its upstream.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UpstreamFact<C> {
    /// It joined its upstream on the channel.
    Connected(C),
    /// Its upstream announced a switch to `target` at `at`.
    SwitchAnnounced {
        /// The channel, one of the instance's.
        target: C,
        /// What the station does until the switch.
        mode: ChannelSwitchMode,
        /// When the upstream switches.
        at: Instant,
    },
    /// Its upstream runs wider than the port stands, or on the other side of its primary channel, as this channel
    /// of the same primary, one of the instance's. Nobody waits for the port there at a time, and nothing rests until it
    /// goes: what was granted before goes first, and our access point runs on. It is said by each beacon until the port is
    /// there: a way that did not begin, or that was dropped with a link or a move, is not ordered again without it.
    Widened(C),
    /// It lost its upstream without an announcement.
    Lost,
    /// It has no link and seeks none: its connect came to nothing, or its link is over. An access point
    /// of ours that gave way to it goes back.
    NoLink,
}

/// A move of the radio, one at a time: the next is ordered behind the end of the last.
#[derive(Debug, Eq, PartialEq)]
pub enum MoveOrder<C> {
    /// To this channel, from `from` on, and to stay there. No BSS of ours runs.
    Home { to: C, from: Instant },
    /// To this channel of the same primary, from `from` on, and to stay there. Whatever runs goes on.
    Widens { to: C, from: Instant },
    /// With our BSS, which announced this switch.
    Bss { to: C, at: Instant },
    /// To this channel for the station alone, and home again: it begins between `from` and `latest`,
    /// and the way home begins at `back`.
    Absence {
        to: C,
        from: Instant,
        latest: Instant,
        back: Instant,
    },
    /// RF is closed, for the station alone: it begins between `from` and `latest`, and the way back begins at `back`, or
    /// before it as somebody waits for the air.
    Sleep {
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
    C,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    /// Tell the station.
    Station(StationNotice<'id, C, Path>),
    /// Tell the access point.
    AccessPoint(AccessPointCommand<C>),
    /// Order this of the radio. [`Arbiter::moved`] or [`Arbiter::ends`] answers it.
    Move(MoveOrder<C>),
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
    /// How long before its beginning a move is ordered: the time that the data's level needs to have
    /// it. A halt waits for a move at the most, so for this and the longest absence.
    pub lead: Duration,
    /// The shortest listening worth an absence.
    pub min_listen: Duration,
    /// How the access point follows its upstream.
    pub follow: ApFollowPolicy,
    /// How the search for a lost upstream spaces its absences.
    pub search: ApSearchPolicy,
    /// Behind which time a visit stops our access point for the search of a lost upstream.
    pub loss: UpstreamLossPolicy,
}

impl ArbiterPolicy {
    /// The policy of a station alone.
    ///
    /// # Errors
    ///
    /// The follow interval's bounds are inverted, or an absence has no room for its two ways, the
    /// shortest listening and a lead's worth of delay at its beginning.
    pub const fn alone<K: Ieee80211Capabilities>(
        self,
    ) -> Result<CheckedArbiterPolicy<StationChannel<K>>, ArbiterPolicyError> {
        match self.fits() {
            Ok(()) => Ok(CheckedArbiterPolicy {
                policy: self,
                beacons: (),
            }),
            Err(error) => Err(error),
        }
    }

    /// The policy of a station beside an access point whose beacons are `beacons` apart: the longest
    /// absence lies between two of them, a guard from each. Below that it does not build:
    ///
    /// ```compile_fail,E0080
    /// use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
    /// use oer_protocols_ieee80211_core_arbiter::{ArbiterPolicy, CheckedArbiterPolicy};
    /// use oer_protocols_ieee80211_testing_model::ModelCaps;
    /// use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
    /// const BEACONS: BeaconInterval = BeaconInterval::new(TimeUnits::new(38)).unwrap();
    /// const _: () = match ArbiterPolicy::DEFAULT.beside::<ModelCaps>(BEACONS) {
    ///     Ok(_) => {}
    ///     Err(_) => panic!("an absence would reach over a beacon"),
    /// };
    /// ```
    /// ```
    /// use oer_protocols_ieee80211_contracts_lower_mac::Ieee80211Capabilities;
    /// use oer_protocols_ieee80211_core_arbiter::{ArbiterPolicy, CheckedArbiterPolicy};
    /// use oer_protocols_ieee80211_testing_model::ModelCaps;
    /// use oer_protocols_ieee80211_wire::tsf::{BeaconInterval, TimeUnits};
    /// const BEACONS: BeaconInterval = BeaconInterval::new(TimeUnits::new(39)).unwrap();
    /// const _: () = match ArbiterPolicy::DEFAULT.beside::<ModelCaps>(BEACONS) {
    ///     Ok(_) => {}
    ///     Err(_) => panic!("an absence would reach over a beacon"),
    /// };
    /// ```
    ///
    /// # Errors
    ///
    /// As [`Self::alone`], or the interval is too short.
    pub const fn beside<K: Ieee80211Capabilities>(
        self,
        beacons: BeaconInterval,
    ) -> Result<CheckedArbiterPolicy<BssChannel<K>>, ArbiterPolicyError> {
        if let Err(error) = self.fits() {
            return Err(error);
        }
        let needed = self
            .absence
            .saturating_add(self.guard)
            .saturating_add(self.guard);
        if needed.as_micros() > beacons.span::<Monotonic>().as_micros() {
            return Err(ArbiterPolicyError::AbsenceOverBeacons { needed });
        }
        Ok(CheckedArbiterPolicy {
            policy: self,
            beacons,
        })
    }

    /// Whether its times fit together.
    const fn fits(&self) -> Result<(), ArbiterPolicyError> {
        let (least, most) = (
            self.follow.min_follow_interval,
            self.follow.max_follow_interval,
        );
        if least.as_micros() > most.as_micros() {
            return Err(ArbiterPolicyError::FollowIntervalOrder);
        }
        let needed = self
            .way()
            .saturating_mul(2)
            .saturating_add(self.min_listen)
            .saturating_add(self.lead);
        if needed.as_micros() > self.absence.as_micros() {
            return Err(ArbiterPolicyError::AbsenceTooShort { needed });
        }
        Ok(())
    }

    /// A 10 ms preparation, absences 2 ms after the TBTT, at most 35 ms with their two ways of at most
    /// 5.5 ms a retune, at least 5 ms of listening, a lead of 5.5 ms, and the coordinator's default
    /// policies.
    ///
    /// They are for an application that keeps its level for 5 ms at a stretch and no longer: a retune, and
    /// an order of one, wait for the stretch that runs. One that computes longer says so by a policy of its
    /// own.
    pub const DEFAULT: Self = Self {
        preparation: Duration::from_millis(10),
        guard: Duration::from_millis(2),
        // Two ways, the shortest listening and the lead: 34.9 ms.
        absence: Duration::from_millis(35),
        // The longest exchange of an HT or HE PPDU, each control frame at 1 Mb/s: an RTS and its CTS,
        // the PPDU of 5.484 ms (IEEE Std 802.11-2024, Table 27-61, aPPDUMaxTime) and its BlockAck, a
        // SIFS between each two. That is 352 + 304 + 5 484 + 448 + 30 us.
        quiet: Duration::from_micros(6_700),
        // Seen on boards at the most: 0.45 ms beside nothing, 5.45 beside stretches of 5 ms.
        retune: Duration::from_micros(5_500),
        // It waits for the same stretch. Not measured apart.
        lead: Duration::from_micros(5_500),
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

/// An arbiter policy whose times fit together, for an instance of the channels `C`: with the interval
/// of its access point's beacons, where it has one.
#[derive(Clone, Copy, Debug)]
pub struct CheckedArbiterPolicy<C: InstanceChannel> {
    policy: ArbiterPolicy,
    beacons: C::Beacons,
}

/// A policy rejected before constructing any arbiter or lease places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArbiterPolicyError {
    /// The minimum follow interval exceeds its ceiling.
    FollowIntervalOrder,
    /// The absence has no room for both ways, the shortest listening and a lead.
    AbsenceTooShort { needed: Duration },
    /// The longest absence and a guard on each side of it, which is this, is longer than the beacons are
    /// apart: our access point would be away at its own beacon's time.
    AbsenceOverBeacons { needed: Duration },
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
    C: InstanceChannel,
    Path: PoolPath = Root<oer_protocols_radio_contracts_installation::LocalId<'id>>,
> {
    policy: ArbiterPolicy,
    beacons: C::Beacons,
    /// The next lease's name.
    next_id: u64,
    owed: Owed<C>,
    leases: working::Leases<'id, C, Path>,
    run: Run<C>,
}

/// Whether the radio runs, as the arbiter was told.
enum Run<C> {
    Off,
    On(Working<C>),
}

/// An instance with an access point: each of its channels is one where the access point may be.
///
/// The arbiter of a station alone has none:
/// ```compile_fail,E0599
/// use oer_protocols_ieee80211_contracts_lower_mac::{Ieee80211Capabilities, StationChannel};
/// use oer_protocols_ieee80211_core_arbiter::Arbiter;
/// fn wants<'id, K: Ieee80211Capabilities>(arbiter: &mut Arbiter<'id, StationChannel<K>>) {
///     arbiter.unwant_access_point();
/// }
/// ```
/// ```
/// use oer_protocols_ieee80211_contracts_lower_mac::{BssChannel, Ieee80211Capabilities};
/// use oer_protocols_ieee80211_core_arbiter::Arbiter;
/// fn wants<'id, K: Ieee80211Capabilities>(arbiter: &mut Arbiter<'id, BssChannel<K>>) {
///     arbiter.unwant_access_point();
/// }
/// ```
impl<K: Ieee80211Capabilities, Path: PoolPath> Arbiter<'_, BssChannel<K>, Path> {
    /// How often our access point sends a beacon, wherever it starts: on [`Self::channel`], by its owner,
    /// or as [`AccessPointCommand::Start`] says.
    pub const fn beacon_interval(&self) -> BeaconInterval {
        self.beacons
    }

    /// The access point is to run, in this run of the radio: beside a connected station on that one's
    /// channel, and without a link on `own`, where the port goes once the station asks for no channel.
    /// The wish ends with the run, by [`Self::unwant_access_point`], or as the access point stops though
    /// nobody told it to.
    pub fn want_access_point(&mut self, now: Instant, own: BssChannel<K>) {
        if let Run::On(run) = &mut self.run {
            run.want_access_point(now, own, &mut self.leases, &mut self.owed);
        }
    }

    /// It is to run no more, and has no channel to go back to: a start that it was not told of is taken
    /// back, and one that runs or comes up is told to stop.
    pub fn unwant_access_point(&mut self) {
        if let Run::On(run) = &mut self.run {
            run.unwant_access_point(&mut self.leases, &mut self.owed);
        }
    }

    /// The access point's fact.
    pub fn access_point(&mut self, fact: AccessPointFact<BssChannel<K>>) {
        if let Run::On(run) = &mut self.run {
            run.access_point(fact, self.beacons, &mut self.leases, &mut self.owed);
        }
    }
}

impl<'id, C: InstanceChannel, Path: PoolPath> Arbiter<'id, C, Path> {
    /// The arbiter of a radio that does not run yet, written into `place`, and the station's places
    /// for its primary lease and its absence.
    pub fn place<'p>(
        place: &'p mut MaybeUninit<Self>,
        CheckedArbiterPolicy { policy, beacons }: CheckedArbiterPolicy<C>,
        _authority: ArbiterAuthority<'id, Path>,
    ) -> (&'p mut Self, StationPlaces<'id, Path>) {
        let arbiter = place.write(Self {
            policy,
            beacons,
            next_id: 0,
            owed: Owed::nothing(),
            leases: working::Leases::free(),
            run: Run::Off,
        });
        (
            arbiter,
            StationPlaces {
                lease: LeasePlace {
                    private: PhantomData,
                },
                absence: AbsencePlace {
                    private: PhantomData,
                },
            },
        )
    }

    /// The radio runs, on `channel`, and stands there. A run is as the first: nothing of the last one
    /// is left but what it owes yet.
    pub fn begins(&mut self, channel: C) {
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
    pub fn channel(&self) -> Option<C> {
        match &self.run {
            Run::On(run) => Some(run.home()),
            Run::Off => None,
        }
    }

    /// The station's fact about its upstream at `now`.
    pub fn upstream(&mut self, now: Instant, fact: UpstreamFact<C>) {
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

    /// The sleep that was ordered ended, and the radio's gate was open again at `open`.
    pub fn woke(&mut self, open: Instant) {
        if let Run::On(run) = &mut self.run {
            run.woke(open, &mut self.leases);
        }
    }

    fn name(&mut self) -> LeaseId<'id, Path> {
        let id = LeaseId(self.next_id, PhantomData);
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    /// Lease `channel` to the station for `dwell`, from `now` on or as soon as it may be. While the
    /// upstream is lost and our access point runs, the visits are a search, spaced by
    /// [`ArbiterPolicy::search`], and the first one behind [`ArbiterPolicy::loss`] stops our access point:
    /// the port is the station's until its connect is over. Where the port remains, the dwell is counted
    /// from the start of the lease, however long that is waited for.
    ///
    /// # Errors
    ///
    /// The radio does not run; the place comes back.
    pub fn visit(
        &mut self,
        now: Instant,
        channel: C,
        dwell: Duration,
        place: LeasePlace<'id, Path>,
    ) -> Result<Visit<'id, C, Path>, (NoRun, LeasePlace<'id, Path>)> {
        let id = self.name();
        let Run::On(run) = &mut self.run else {
            return Err((NoRun, place));
        };
        let after = (&mut self.leases, &mut self.owed);
        let (at, visit) = run.visits(now, id, (channel, dwell), &self.policy, after);
        self.leases.primary = working::Primary::Leased(id, channel, place, at);
        Ok(visit)
    }

    /// Lease `channel` to the station, which joins a network there, until it gives it back.
    ///
    /// Beside an access point on another channel, which follows the station, the stay starts once the
    /// access point's announced move took the port there: its [`Stay::from`] is the expected switch. The
    /// move is never withdrawn, whether the station joins or not.
    ///
    /// # Errors
    ///
    /// Why it may not have the channel now; the place comes back.
    pub fn join(
        &mut self,
        now: Instant,
        channel: C,
        place: LeasePlace<'id, Path>,
    ) -> Result<Stay<'id, Path>, (Refusal, LeasePlace<'id, Path>)> {
        let id = self.name();
        let Run::On(run) = &mut self.run else {
            return Err((Refusal::NoRun, place));
        };
        match run.joins(now, channel, &mut self.owed) {
            Ok((at, from)) => {
                self.leases.primary = working::Primary::Leased(id, channel, place, at);
                Ok(Stay { id, from })
            }
            Err(refusal) => Err((refusal, place)),
        }
    }

    /// For how long the longest absence listens, where nothing delays it: what its two ways leave of it.
    pub const fn longest_listening(&self) -> Duration {
        let ways = self.policy.way().saturating_mul(2);
        self.policy.absence.saturating_sub(ways)
    }

    /// Lease `channel` for `dwell` to a station connected by `home`. It starts a preparation window
    /// later, once the station said [`Self::ready`], and the port returns to the stay's channel.
    ///
    /// # Errors
    ///
    /// The stay does not run now; the place comes back.
    pub fn absence(
        &mut self,
        now: Instant,
        channel: C,
        dwell: Duration,
        home: &Stay<'id, Path>,
        place: AbsencePlace<'id, Path>,
    ) -> Result<Absence<'id, Path>, (NotThere, AbsencePlace<'id, Path>)> {
        let id = self.name();
        let (Run::On(run), true) = (&mut self.run, self.leases.runs(home.id)) else {
            return Err((NotThere, place));
        };
        let span = run.absence(now, (channel, dwell), &self.policy);
        self.leases.absence =
            working::Absence::Leased(id, channel, place, span, working::AwayAt::NotReady);
        Ok(span.absence(id))
    }

    /// What keeps the radio of a station connected by `home` from a sleep, whatever its length; `None`: nothing does. It is
    /// asked ahead of the word to the station's access point, which would be said for nothing. A sleep that is out is in
    /// nobody's way.
    pub fn in_the_way(&self, home: &Stay<'id, Path>) -> Option<InTheWay> {
        match &self.run {
            Run::On(run) if self.leases.runs(home.id) => run.in_the_way(&self.leases),
            Run::On(_) | Run::Off => Some(InTheWay::NotThere),
        }
    }

    /// Have the radio of a station connected by `home` sleep from `now` on, until its way back begins at `back`. Its access
    /// point heard that it does. It goes at once, for nothing of it is to be prepared, and nobody takes it back: what wants
    /// the air is given to the engine, which ends it.
    ///
    /// # Errors
    ///
    /// What is in its way; the place comes back.
    pub fn sleep(
        &mut self,
        now: Instant,
        back: Instant,
        home: &Stay<'id, Path>,
        place: AbsencePlace<'id, Path>,
    ) -> Result<(), (InTheWay, AbsencePlace<'id, Path>)> {
        let (Run::On(run), true) = (&self.run, self.leases.runs(home.id)) else {
            return Err((InTheWay::NotThere, place));
        };
        match run.sleeps(now, back, &self.policy, &self.leases) {
            Ok(at) => {
                self.leases.absence = working::Absence::Sleeps(place, at);
                Ok(())
            }
            Err(why) => Err((why, place)),
        }
    }

    /// The station is ready for `absence`: its access point heard that it leaves. One that is not ready
    /// at its start is cancelled there.
    pub fn ready(&mut self, absence: &Absence<'id, Path>) {
        if let working::Absence::Leased(id, _, _, _, at @ working::AwayAt::NotReady) =
            &mut self.leases.absence
            && *id == absence.id
        {
            *at = working::AwayAt::Ready;
        }
    }

    /// The station gives its visit back. One that did not start is cancelled, one that the port comes
    /// home from ends by its time, and any other ends now. One that ended meanwhile has its notice owed
    /// already, as in [`Self::leave`] and [`Self::stays`].
    pub fn visited(&mut self, visit: Visit<'id, C, Path>) {
        self.given_back(visit.id);
    }

    /// The station gives its stay back, and its link with it. One that did not start is cancelled, and
    /// one that did ends, behind its absence where that is out.
    pub fn leave(&mut self, stay: Stay<'id, Path>) {
        self.given_back(stay.id);
    }

    /// The station gives its absence back. One that did not start is cancelled, and one that did ends by
    /// its time.
    pub fn stays(&mut self, absence: Absence<'id, Path>) {
        self.leases.stays(absence.id);
    }

    fn given_back(&mut self, id: LeaseId<'id, Path>) {
        let runs = self.leases.runs(id);
        let ends = self.leases.release(id);
        if let Run::On(run) = &mut self.run {
            if runs {
                run.link_ends();
            }
            run.follow_ends(ends);
        }
    }

    /// The next action at `now`, if any. The owner takes every action before it waits again.
    #[must_use = "perform the action before waiting"]
    pub fn poll_action(&mut self, now: Instant) -> Option<ArbiterAction<'id, C, Path>> {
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
    fn poll_notice(&mut self) -> Option<ArbiterAction<'id, C, Path>> {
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
                working::Absence::Leased(..)
                | working::Absence::Ended(..)
                | working::Absence::Sleeps(..)
                | working::Absence::Woke(..) => None,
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
/// after one of the schedule's TBTTs. Past the clock's end it is that end.
fn slot<C>(schedule: &ApSchedule<C>, earliest: Instant, guard: Duration) -> Instant {
    let first = schedule.next_tbtt.saturating_add(guard);
    let interval = schedule.beacon_interval;
    let steps = interval.covering(earliest.saturating_duration_since(first));
    first.saturating_add(interval.span().saturating_mul(steps))
}

#[cfg(test)]
mod tests;
