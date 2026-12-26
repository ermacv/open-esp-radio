//! The run of a network: its security, its group keys and how far it is.
//!
//! What a run needs is in the variant of [`Security`] it serves, and what it
//! drew is in the state that holds it: a run that stops has no key.

use oer_portable_crypto_contracts_engine::random::{RandomRefused, RandomSource};
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_contracts_security::Ccmp128Key;
use oer_protocols_ieee80211_core_datapath::engine::NotStarted;
use oer_protocols_ieee80211_core_security_rsn::{
    Pmk,
    frames::{RsnGtk, RsnIgtk},
    pmksa::PmksaCache,
    sae::anti_clogging::SaeTokenKey,
    sae::computation::SaeCredential,
    sae::responder::SaeResponder,
};
use oer_protocols_ieee80211_wire::bip::IgtkKeyId;
use oer_protocols_ieee80211_wire::ccmp::GroupKeyId;
use oer_protocols_ieee80211_wire::security::SaePwe;

use super::admission::Admission;
use super::{ApNotServing, ApNotice, ApStartRefused};
use crate::security_policy::ApSecurityPolicy;

/// The Key ID of the one group key of a run.
const GROUP_KEY_ID: GroupKeyId = match GroupKeyId::new(1) {
    Some(id) => id,
    None => panic!("1 is a group key's identifier"),
};

/// The network's security, its run and what that run holds.
pub(super) enum Security {
    Open(Run<NoKeys>),
    Wpa2 {
        pmk: Pmk,
        run: Run<RsnGtk>,
    },
    Wpa3 {
        credential: SaeCredential,
        run: Run<Wpa3Keys>,
    },
}

/// What a run of an open network holds.
pub(super) struct NoKeys;

/// What a run of a WPA3 network holds.
pub(super) struct Wpa3Keys {
    pub gtk: RsnGtk,
    /// The one owner of the IGTK. Each client is told of it in its Message 3,
    /// and the access point sends no group-addressed frame under it: none of
    /// its packet numbers is ever used.
    pub igtk: RsnIgtk,
    /// The key of the anti-clogging tokens the run's exchanges ask for.
    pub tokens: SaeTokenKey,
}

/// The run of a network, whose keys are `S`.
pub(super) enum Run<S> {
    Idle,
    /// The run's keys, drawn at its start. The engine has the BSS and its group key before any
    /// client is admitted.
    Keyed(S, Keyed),
    /// Every client leaves, or left with the port's stop; then the interface is left empty, and the
    /// application is told.
    Stopping(Interface, Curve),
    /// The application is told that the network is not up.
    Refused(NotStarted),
}

/// How far a run with its keys is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Keyed {
    /// The engine is to start the BSS.
    Start,
    Starting,
    /// The application is told that the network is up.
    Opening,
    Serving,
}

/// What the engine has of a run that stops.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Interface {
    Empty,
    /// The start is on its way.
    Starting,
    Up,
    /// The stop is.
    Stopping,
}

/// Whether a run that stops waits for an operation of the curve engine that is on its way.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Curve {
    Awaited,
    /// The port stopped under the run, and the operation is not the port's.
    Left,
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

/// The group keys a client is told of in its Message 3.
#[derive(Clone, Copy)]
pub(super) struct GroupKeys<'m> {
    pub gtk: &'m RsnGtk,
    /// Of a network that protects its management frames.
    pub igtk: Option<&'m RsnIgtk>,
}

/// The keys of a run.
pub(super) trait RunKeys {
    /// `None` of an open network's.
    fn group(&self) -> Option<GroupKeys<'_>>;
}

impl RunKeys for NoKeys {
    fn group(&self) -> Option<GroupKeys<'_>> {
        None
    }
}

impl RunKeys for RsnGtk {
    fn group(&self) -> Option<GroupKeys<'_>> {
        Some(GroupKeys {
            gtk: self,
            igtk: None,
        })
    }
}

impl RunKeys for Wpa3Keys {
    fn group(&self) -> Option<GroupKeys<'_>> {
        Some(GroupKeys {
            gtk: &self.gtk,
            igtk: Some(&self.igtk),
        })
    }
}

/// The key of a protected network's group.
pub(super) struct NetworkKey {
    pub key_id: GroupKeyId,
    pub key: Ccmp128Key,
}

/// What a run owes before anything else.
pub(super) enum RunStep<const CLIENTS: usize> {
    /// The engine is to start the BSS, with this key of the group's when it protects its links.
    Start(Option<NetworkKey>),
    Notify(ApNotice<CLIENTS>),
}

/// A network that serves, as its steps need it: the group keys that a client is told of, and the
/// credential with which the exchanges of a WPA3 network compute.
#[derive(Clone, Copy)]
pub(super) struct Serves<'m> {
    pub group: Option<GroupKeys<'m>>,
    pub credential: Option<&'m SaeCredential>,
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
            Self::Keyed(_, Keyed::Start | Keyed::Starting | Keyed::Opening) => Phase::Starting,
            Self::Keyed(_, Keyed::Serving) => Phase::Serving,
            Self::Stopping(..) => Phase::Stopping,
            Self::Refused(_) => Phase::Ended,
        }
    }

    /// Begin a run with the keys `draw` gives.
    fn start(
        &mut self,
        draw: impl FnOnce() -> Result<S, RandomRefused>,
    ) -> Result<(), ApStartRefused> {
        if self.phase() != Phase::Idle {
            return Err(ApStartRefused::Serving);
        }
        *self = Self::Keyed(
            draw().map_err(|RandomRefused| ApStartRefused::NoRandom)?,
            Keyed::Start,
        );
        Ok(())
    }

    /// Begin its stop: the run's secrets erase, and the interface is left empty when nobody is
    /// left.
    fn stop(&mut self) -> Result<(), ApNotServing> {
        let has = self.interface().ok_or(ApNotServing)?;
        *self = Self::Stopping(has, Curve::Awaited);
        Ok(())
    }

    /// What the engine has of a run that does not stop yet.
    const fn interface(&self) -> Option<Interface> {
        match self {
            Self::Keyed(_, Keyed::Start) => Some(Interface::Empty),
            Self::Keyed(_, Keyed::Starting) => Some(Interface::Starting),
            Self::Keyed(_, Keyed::Opening | Keyed::Serving) => Some(Interface::Up),
            Self::Idle | Self::Stopping(..) | Self::Refused(_) => None,
        }
    }

    /// The port stopped under it: it stops as any, since the engine has the facts of its BSS until
    /// the end of its stop.
    fn finish(&mut self) {
        match (self.interface(), &mut *self) {
            (Some(has), _) => *self = Self::Stopping(has, Curve::Left),
            (None, Self::Stopping(_, curve)) => *curve = Curve::Left,
            (None, Self::Idle | Self::Keyed(..) | Self::Refused(_)) => {}
        }
    }

    /// Whether its stop waits for the curve engine.
    const fn curve(&self) -> Curve {
        match self {
            Self::Stopping(_, curve) => *curve,
            Self::Idle | Self::Keyed(..) | Self::Refused(_) => Curve::Awaited,
        }
    }

    /// Its start came to `starts`.
    fn started(&mut self, starts: Result<(), NotStarted>) {
        match (&mut *self, starts) {
            (Self::Keyed(_, step @ Keyed::Starting), Ok(())) => *step = Keyed::Opening,
            (Self::Keyed(_, Keyed::Starting), Err(why)) => *self = Self::Refused(why),
            (Self::Stopping(has @ Interface::Starting, _), starts) => {
                *has = match starts {
                    Ok(()) => Interface::Up,
                    Err(_) => Interface::Empty,
                };
            }
            // It is of a run that ended.
            (Self::Idle | Self::Keyed(..) | Self::Stopping(..) | Self::Refused(_), _) => {}
        }
    }

    /// The interface is empty.
    const fn stopped(&mut self) {
        if let Self::Stopping(has @ Interface::Stopping, _) = self {
            *has = Interface::Empty;
        }
    }

    /// Every client left and nothing else is on its way: what is left of the run, handed out;
    /// `None` while its start or its stop is on its way, and of a run that does not stop.
    fn cleared(&mut self) -> Option<Cleared> {
        match self {
            Self::Stopping(Interface::Empty, _) => {
                *self = Self::Idle;
                Some(Cleared::Stopped)
            }
            Self::Stopping(has @ Interface::Up, _) => {
                *has = Interface::Stopping;
                Some(Cleared::Stop)
            }
            Self::Stopping(Interface::Starting | Interface::Stopping, _)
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
            Self::Keyed(keys, step @ Keyed::Start) if may_start == MayStart::Yes => {
                *step = Keyed::Starting;
                Some(RunStep::Start(keys.group().map(
                    |GroupKeys { gtk, .. }| NetworkKey {
                        key_id: gtk.key_id(),
                        key: gtk.install_key(),
                    },
                )))
            }
            Self::Keyed(_, step @ Keyed::Opening) => {
                *step = Keyed::Serving;
                Some(RunStep::Notify(ApNotice::Started))
            }
            &mut Self::Refused(why) => {
                *self = Self::Idle;
                Some(RunStep::Notify(ApNotice::NotStarted(why)))
            }
            Self::Idle | Self::Keyed(..) | Self::Stopping(..) => None,
        }
    }

    /// Its keys, while it serves.
    fn serving(&self) -> Option<&S> {
        match self {
            Self::Keyed(keys, Keyed::Serving) => Some(keys),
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
            Security::Wpa3 { run: $run, .. } => $of,
        }
    };
}

impl Security {
    pub(super) const fn phase(&self) -> Phase {
        of_run!(self, run => run.phase())
    }

    /// Begin a run. A protected one draws its keys from `random`.
    pub(super) fn start<R: RandomSource>(&mut self, random: &mut R) -> Result<(), ApStartRefused> {
        match self {
            Self::Open(run) => run.start(|| Ok(NoKeys)),
            Self::Wpa2 { run, .. } => run.start(|| RsnGtk::draw(GROUP_KEY_ID, random)),
            Self::Wpa3 { run, .. } => run.start(|| {
                Ok(Wpa3Keys {
                    gtk: RsnGtk::draw(GROUP_KEY_ID, random)?,
                    igtk: RsnIgtk::draw(IgtkKeyId::Four, random)?,
                    tokens: SaeTokenKey::draw(random)?,
                })
            }),
        }
    }

    pub(super) fn stop(&mut self) -> Result<(), ApNotServing> {
        of_run!(self, run => run.stop())
    }

    pub(super) fn finish(&mut self) {
        of_run!(self, run => run.finish());
    }

    pub(super) fn started(&mut self, starts: Result<(), NotStarted>) {
        of_run!(self, run => run.started(starts));
    }

    pub(super) const fn curve(&self) -> Curve {
        of_run!(self, run => run.curve())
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

    /// What the steps of a network that serves need; `None` of one that does not.
    pub(super) fn serves(&self) -> Option<Serves<'_>> {
        let (group, credential) = match self {
            Self::Open(run) => (run.serving()?.group(), None),
            Self::Wpa2 { run, .. } => (run.serving()?.group(), None),
            Self::Wpa3 { run, credential } => (run.serving()?.group(), Some(credential)),
        };
        Some(Serves { group, credential })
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
                let _: &RsnGtk = run.serving()?;
                Admission::Wpa2(pmk)
            }
            Self::Wpa3 { run, .. } => Admission::Wpa3 {
                pmksa,
                exchanges,
                tokens: &run.serving()?.tokens,
            },
        })
    }

    /// Whether the network protects its links, as its Privacy bit says.
    pub(super) const fn policy(&self) -> ApSecurityPolicy {
        match self {
            Self::Open(_) => ApSecurityPolicy::Open,
            Self::Wpa2 { .. } => ApSecurityPolicy::Wpa2Personal,
            Self::Wpa3 { .. } => ApSecurityPolicy::Wpa3Personal,
        }
    }
}
