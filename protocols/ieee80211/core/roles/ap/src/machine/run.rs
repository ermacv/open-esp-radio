//! The run of a network: its security, its group keys and how far it is.
//!
//! What a run needs is in the variant of [`Security`] it serves, and what it
//! drew is in the state that holds it: a run that stops has no key.

use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_portable_time_values::Instant;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_datapath::engine::NotStarted;
use oer_protocols_ieee80211_core_security_rsn::{
    Pmk, pmksa::PmksaCache, sae::anti_clogging::SaeTokenKey, sae::computation::SaeCredential,
    sae::responder::SaeResponder,
};
use oer_protocols_ieee80211_wire::ap::profile::ApChannel;

use crate::profile::ApSecurity;
use oer_protocols_ieee80211_wire::security::SaePwe;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;

use super::admission::{Admission, SaeAdmission};
use super::renewal::{Group, NetworkKey, NetworkKeys};
use super::{ApNotServing, ApNotice, ApStartRefused};
use crate::security_policy::{ApSecurityPolicy, RsnOverriding};

/// The network's security, its run and what that run holds.
pub(super) enum Security {
    Open(Run<NoKeys>),
    Wpa2 {
        pmk: Pmk,
        run: Run<NetworkKeys>,
    },
    Wpa2AndWpa3 {
        pmk: Pmk,
        credential: SaeCredential,
        transition: PersonalTransition,
        overriding: RsnOverriding,
        run: Run<SaeKeys>,
    },
    Wpa3 {
        credential: SaeCredential,
        transition: PersonalTransition,
        run: Run<SaeKeys>,
    },
}

/// What a run of an open network holds.
pub(super) struct NoKeys;

/// What a run of a network that offers SAE holds.
pub(super) struct SaeKeys {
    pub group: NetworkKeys,
    /// The key of the anti-clogging tokens the run's exchanges ask for.
    pub tokens: SaeTokenKey,
}

/// The run of a network, whose keys are `S`.
pub(super) enum Run<S> {
    Idle,
    /// The run's keys, drawn at its start. The engine has the BSS and its group key before any
    /// client is admitted.
    Keyed(S, Keyed, Air),
    /// Every client leaves, or left with the port's stop; then the interface is left empty, and the
    /// application is told.
    Stopping(Interface, Air),
    /// The application is told that the network is not up.
    Refused(NotStarted),
}

/// Where a run is on the air: its channel is said here alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Air {
    pub channel: ApChannel,
    pub interval: BeaconInterval,
    pub goes: Goes,
}

/// Whether the network goes to another channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Goes {
    Stays,
    /// The engine says so in its beacons: the new channel begins at the instant.
    To(ApChannel, Instant),
}

impl Air {
    /// The time is `now`: the network is on its new channel from that one's beginning.
    fn settle(&mut self, now: Instant) {
        if let Goes::To(channel, begins) = self.goes
            && begins <= now
        {
            *self = Self {
                channel,
                interval: self.interval,
                goes: Goes::Stays,
            };
        }
    }
}

/// How far a run with its keys is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Keyed {
    /// The engine is to start the BSS.
    Start,
    Starting,
    /// The application is told that the network is up, its TSF counting from this instant.
    Opening(Instant),
    Serving,
}

/// What the engine has of a run that stops.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Interface {
    Empty,
    /// The start is on its way.
    Starting,
    Up,
    /// It is up, and is told first that the network closes.
    Closes,
    /// The stop is.
    Stopping,
}

/// A run, as the inputs ask of it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Phase {
    Idle,
    Starting,
    Serving,
    Stopping,
    Ended,
}

/// The keys of a run.
pub(super) trait RunKeys {
    /// `None` of an open network's.
    fn group(&self) -> Option<&NetworkKeys>;
    /// The same, to change them.
    fn group_mut(&mut self) -> Option<&mut NetworkKeys>;
}

impl RunKeys for NoKeys {
    fn group(&self) -> Option<&NetworkKeys> {
        None
    }

    fn group_mut(&mut self) -> Option<&mut NetworkKeys> {
        None
    }
}

impl RunKeys for NetworkKeys {
    fn group(&self) -> Option<&NetworkKeys> {
        Some(self)
    }

    fn group_mut(&mut self) -> Option<&mut NetworkKeys> {
        Some(self)
    }
}

impl RunKeys for SaeKeys {
    fn group(&self) -> Option<&NetworkKeys> {
        Some(&self.group)
    }

    fn group_mut(&mut self) -> Option<&mut NetworkKeys> {
        Some(&mut self.group)
    }
}

/// What a run owes before anything else.
pub(super) enum RunStep<const CLIENTS: usize> {
    /// The engine is to start the BSS, with this key of the group's when it protects its links.
    Start(Option<NetworkKey>),
    /// It is to keep nothing for a client that sleeps any more.
    Closes,
    Notify(ApNotice<CLIENTS>),
}

/// A network that serves, as its steps need it.
#[derive(Clone, Copy)]
pub(super) struct Serves<'m> {
    /// The group's keys, of which a client is told.
    pub group: Option<Group<'m>>,
    /// Of a network that offers SAE: the credential with which its exchanges compute, and what a client that
    /// came by it is told of the whole network.
    pub sae: Option<(&'m SaeCredential, PersonalTransition)>,
}

/// What is left of a run whose clients left.
pub(super) enum Cleared {
    /// The engine is to leave the interface empty.
    Stop,
    /// Nothing, and the run is idle: the application is told.
    Stopped,
}

impl<S> Run<S> {
    const fn phase(&self) -> Phase {
        match self {
            Self::Idle => Phase::Idle,
            Self::Keyed(_, Keyed::Start | Keyed::Starting | Keyed::Opening(_), _) => {
                Phase::Starting
            }
            Self::Keyed(_, Keyed::Serving, _) => Phase::Serving,
            Self::Stopping(..) => Phase::Stopping,
            Self::Refused(_) => Phase::Ended,
        }
    }

    /// Begin a run with the keys `draw` gives.
    fn start(
        &mut self,
        air: Air,
        draw: impl FnOnce() -> Result<S, RandomRefused>,
    ) -> Result<(), ApStartRefused> {
        if self.phase() != Phase::Idle {
            return Err(ApStartRefused::Serving);
        }
        *self = Self::Keyed(
            draw().map_err(|RandomRefused| ApStartRefused::NoRandom)?,
            Keyed::Start,
            air,
        );
        Ok(())
    }

    /// Begin its stop: the run's secrets erase, and the interface is left empty when nobody is
    /// left.
    fn stop(&mut self) -> Result<(), ApNotServing> {
        let (has, air) = self.interface().ok_or(ApNotServing)?;
        let has = match has {
            Interface::Up => Interface::Closes,
            // It has no client to wait for.
            has @ (Interface::Empty
            | Interface::Starting
            | Interface::Closes
            | Interface::Stopping) => has,
        };
        *self = Self::Stopping(has, air);
        Ok(())
    }

    /// What the engine has of a run that does not stop yet, and where that is.
    const fn interface(&self) -> Option<(Interface, Air)> {
        match self {
            Self::Keyed(_, Keyed::Start, air) => Some((Interface::Empty, *air)),
            Self::Keyed(_, Keyed::Starting, air) => Some((Interface::Starting, *air)),
            Self::Keyed(_, Keyed::Opening(_) | Keyed::Serving, air) => Some((Interface::Up, *air)),
            Self::Idle | Self::Stopping(..) | Self::Refused(_) => None,
        }
    }

    /// The port stopped under it: it stops as any, since the engine has the facts of its BSS until
    /// the end of its stop.
    fn finish(&mut self) {
        if let Some((has, air)) = self.interface() {
            *self = Self::Stopping(has, air);
        }
    }

    /// Where it is on the air, from its start to the end of its stop.
    const fn air(&self) -> Option<Air> {
        match self {
            Self::Keyed(_, _, air) | Self::Stopping(_, air) => Some(*air),
            Self::Idle | Self::Refused(_) => None,
        }
    }

    const fn air_mut(&mut self) -> Option<&mut Air> {
        match self {
            Self::Keyed(_, _, air) | Self::Stopping(_, air) => Some(air),
            Self::Idle | Self::Refused(_) => None,
        }
    }

    /// Its start came to `starts`.
    fn started(&mut self, starts: Result<Instant, NotStarted>) {
        match (&mut *self, starts) {
            (Self::Keyed(_, step @ Keyed::Starting, _), Ok(zero)) => *step = Keyed::Opening(zero),
            (Self::Keyed(_, Keyed::Starting, _), Err(why)) => *self = Self::Refused(why),
            (Self::Stopping(has @ Interface::Starting, ..), starts) => {
                *has = match starts {
                    Ok(_) => Interface::Up,
                    Err(_) => Interface::Empty,
                };
            }
            // It is of a run that ended.
            (Self::Idle | Self::Keyed(..) | Self::Stopping(..) | Self::Refused(_), _) => {}
        }
    }

    /// The interface is empty.
    const fn stopped(&mut self) {
        if let Self::Stopping(has @ Interface::Stopping, ..) = self {
            *has = Interface::Empty;
        }
    }

    /// Every client left and nothing else is on its way: what is left of the run, handed out;
    /// `None` while its start or its stop is on its way, and of a run that does not stop.
    fn cleared(&mut self) -> Option<Cleared> {
        match self {
            Self::Stopping(Interface::Empty, ..) => {
                *self = Self::Idle;
                Some(Cleared::Stopped)
            }
            Self::Stopping(has @ Interface::Up, ..) => {
                *has = Interface::Stopping;
                Some(Cleared::Stop)
            }
            Self::Stopping(Interface::Starting | Interface::Closes | Interface::Stopping, ..)
            | Self::Idle
            | Self::Keyed(..)
            | Self::Refused(_) => None,
        }
    }
}

/// Whether the engine may be given a start: the last run's start, its stop, its protection
/// and its words to its clients ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum MayStart {
    Yes,
    No,
}

impl<S: RunKeys> Run<S> {
    /// What the run owes now, handed out.
    fn step<const CLIENTS: usize>(&mut self, may_start: MayStart) -> Option<RunStep<CLIENTS>> {
        match self {
            Self::Keyed(keys, step @ Keyed::Start, _) if may_start == MayStart::Yes => {
                *step = Keyed::Starting;
                Some(RunStep::Start(keys.group().map(NetworkKeys::first)))
            }
            &mut Self::Keyed(_, ref mut step @ Keyed::Opening(zero), _) => {
                *step = Keyed::Serving;
                Some(RunStep::Notify(ApNotice::Started { zero }))
            }
            &mut Self::Refused(why) => {
                *self = Self::Idle;
                Some(RunStep::Notify(ApNotice::NotStarted(why)))
            }
            Self::Stopping(has @ Interface::Closes, _) => {
                *has = Interface::Up;
                Some(RunStep::Closes)
            }
            Self::Idle | Self::Keyed(..) | Self::Stopping(..) => None,
        }
    }

    /// The group's, to change them while it serves.
    fn changing(&mut self) -> Option<&mut NetworkKeys> {
        match self {
            Self::Keyed(keys, Keyed::Serving, _) => keys.group_mut(),
            Self::Idle | Self::Keyed(..) | Self::Stopping(..) | Self::Refused(_) => None,
        }
    }

    /// Its keys, while it serves.
    fn serving(&self) -> Option<&S> {
        match self {
            Self::Keyed(keys, Keyed::Serving, _) => Some(keys),
            Self::Idle | Self::Keyed(..) | Self::Stopping(..) | Self::Refused(_) => None,
        }
    }
}

/// What is the same of a run whatever its keys are.
macro_rules! of_run {
    ($security:expr, $run:ident => $of:expr) => {
        match $security {
            Security::Open($run) => $of,
            Security::Wpa2 { run: $run, .. } => $of,
            Security::Wpa2AndWpa3 { run: $run, .. } => $of,
            Security::Wpa3 { run: $run, .. } => $of,
        }
    };
}

impl Security {
    /// A network's that has no run yet.
    #[inline(always)]
    pub(super) fn of(security: &ApSecurity) -> Self {
        match security {
            ApSecurity::Open => Self::Open(Run::Idle),
            ApSecurity::Wpa2 { pmk } => Self::Wpa2 {
                pmk: pmk.duplicate(),
                run: Run::Idle,
            },
            ApSecurity::Wpa2AndWpa3 {
                pmk,
                credential,
                transition,
                overriding,
            } => Self::Wpa2AndWpa3 {
                transition: *transition,
                overriding: *overriding,
                pmk: pmk.duplicate(),
                credential: credential.duplicate(),
                run: Run::Idle,
            },
            ApSecurity::Wpa3 {
                credential,
                transition,
            } => Self::Wpa3 {
                transition: *transition,
                credential: credential.duplicate(),
                run: Run::Idle,
            },
        }
    }

    pub(super) const fn phase(&self) -> Phase {
        of_run!(self, run => run.phase())
    }

    /// Begin a run. A protected one draws its keys from `random`.
    pub(super) fn start<R: RandomSource>(
        &mut self,
        air: Air,
        random: &mut R,
    ) -> Result<(), ApStartRefused> {
        match self {
            Self::Open(run) => run.start(air, || Ok(NoKeys)),
            Self::Wpa2 { run, .. } => run.start(air, || NetworkKeys::draw(random)),
            Self::Wpa2AndWpa3 { run, .. } | Self::Wpa3 { run, .. } => run.start(air, || {
                Ok(SaeKeys {
                    group: NetworkKeys::draw(random)?,
                    tokens: SaeTokenKey::draw(random)?,
                })
            }),
        }
    }

    /// Where its run is, as it was settled last.
    pub(super) const fn air(&self) -> Option<Air> {
        of_run!(self, run => run.air())
    }

    /// Where its run is at `now`.
    pub(super) fn settle(&mut self, now: Instant) -> Option<Air> {
        let air = of_run!(self, run => run.air_mut())?;
        air.settle(now);
        Some(*air)
    }

    /// The engine announces that the network goes to `target`, whose channel begins at `begins`.
    pub(super) fn goes(&mut self, target: ApChannel, begins: Instant) {
        if let Some(air) = of_run!(self, run => run.air_mut()) {
            air.goes = Goes::To(target, begins);
        }
    }

    pub(super) fn stop(&mut self) -> Result<(), ApNotServing> {
        of_run!(self, run => run.stop())
    }

    pub(super) fn finish(&mut self) {
        of_run!(self, run => run.finish());
    }

    pub(super) fn started(&mut self, starts: Result<Instant, NotStarted>) {
        of_run!(self, run => run.started(starts));
    }

    pub(super) const fn stopped(&mut self) {
        of_run!(self, run => run.stopped());
    }

    pub(super) fn cleared(&mut self) -> Option<Cleared> {
        of_run!(self, run => run.cleared())
    }

    /// What the run owes now, handed out.
    pub(super) fn step<const CLIENTS: usize>(
        &mut self,
        may_start: MayStart,
    ) -> Option<RunStep<CLIENTS>> {
        of_run!(self, run => run.step(may_start))
    }

    /// The keys of its group while a network that protects its links serves, to change them.
    pub(super) fn group_keys(&mut self) -> Option<&mut NetworkKeys> {
        of_run!(self, run => run.changing())
    }

    /// When those keys next need a step without an input.
    pub(super) fn renewal_deadline(&self) -> Option<Instant> {
        of_run!(self, run => run.serving().and_then(RunKeys::group).and_then(NetworkKeys::deadline))
    }

    /// What the steps of a network that serves need; `None` of one that does not.
    pub(super) fn serves(&self) -> Option<Serves<'_>> {
        Some(match self {
            Self::Open(run) => Serves {
                group: run.serving()?.group().map(NetworkKeys::now),
                sae: None,
            },
            Self::Wpa2 { run, .. } => Serves {
                group: run.serving()?.group().map(NetworkKeys::now),
                sae: None,
            },
            Self::Wpa2AndWpa3 {
                run,
                credential,
                transition,
                ..
            }
            | Self::Wpa3 {
                run,
                credential,
                transition,
            } => Serves {
                group: run.serving()?.group().map(NetworkKeys::now),
                sae: Some((credential, *transition)),
            },
        })
    }

    /// What admits a client now: nothing unless the network serves.
    pub(super) fn admission<'m, 'r, const EXCHANGES: usize>(
        &'m self,
        exchanges: &'m mut SaeResponder<'r, EXCHANGES>,
        pmksa: &'m mut PmksaCache<IndividualAddress, SaePwe>,
    ) -> Option<Admission<'m, 'r, EXCHANGES>> {
        Some(match self {
            Self::Open(run) => {
                let NoKeys = run.serving()?;
                Admission::Open
            }
            Self::Wpa2 { pmk, run } => {
                let _: &NetworkKeys = run.serving()?;
                Admission::Wpa2(pmk)
            }
            Self::Wpa2AndWpa3 {
                pmk,
                run,
                overriding,
                ..
            } => Admission::Wpa2AndWpa3(
                (pmk, *overriding),
                SaeAdmission {
                    pmksa,
                    exchanges,
                    tokens: &run.serving()?.tokens,
                },
            ),
            Self::Wpa3 { run, .. } => Admission::Wpa3(SaeAdmission {
                pmksa,
                exchanges,
                tokens: &run.serving()?.tokens,
            }),
        })
    }

    /// Whether the network protects its links, as its Privacy bit says.
    pub(super) const fn policy(&self) -> ApSecurityPolicy {
        match self {
            Self::Open(_) => ApSecurityPolicy::Open,
            Self::Wpa2 { .. } => ApSecurityPolicy::Wpa2,
            Self::Wpa2AndWpa3 { overriding, .. } => ApSecurityPolicy::Wpa2AndWpa3(*overriding),
            Self::Wpa3 { .. } => ApSecurityPolicy::Wpa3,
        }
    }
}
