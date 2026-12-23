//! The run of a network: its security, its group keys and how far it is.
//!
//! What a run needs is in the variant of [`Security`] it serves, and what it
//! drew is in the state that holds it: a run that stops has no key but the
//! place of the one in the port.

use oer_portable_crypto_contracts_engine::random::RandomRefused;
use oer_protocols_ieee802_wire::IndividualAddress;
use oer_protocols_ieee80211_core_security_rsn::{
    Pmk,
    frames::{RsnGtk, RsnIgtk},
    pmksa::PmksaCache,
    sae::anti_clogging::SaeTokenKey,
    sae::computation::SaeCredential,
    sae::responder::SaeResponder,
};
use oer_protocols_ieee80211_wire::security::SaePwe;

use super::admission::Admission;
use super::{ApAction, ApNotServing, ApNotice, ApStartRefused};
use crate::client::PortKey;
use crate::security_policy::ApSecurityPolicy;

/// The network's security, its run and what that run holds.
pub(super) enum Security {
    Open(OpenRun),
    Wpa2 {
        pmk: Pmk,
        run: ProtectedRun<RsnGtk>,
    },
    Wpa3 {
        credential: SaeCredential,
        run: ProtectedRun<Wpa3Keys>,
    },
}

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

/// The run of a network without keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum OpenRun {
    Idle,
    /// The application is told that the network is up.
    Opening,
    Serving,
    /// Every client leaves.
    Stopping,
    /// The application is told that the network is down.
    Ended,
}

/// The run of a protected network, whose keys are `K`.
pub(super) enum ProtectedRun<K> {
    Idle,
    /// The run's keys, drawn at its start. The group key is installed before
    /// any client is admitted.
    Keyed(K, Keyed),
    /// Every client leaves; then the group key comes off.
    Stopping(PortKey),
    /// The application is told that the network is down.
    Ended,
}

/// How far a run with its group key is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Keyed {
    /// The key is to be written.
    Install,
    KeyOut,
    /// The application is told that the network is up.
    Opening,
    Serving,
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

/// The keys of a protected run.
pub(super) trait RunKeys {
    fn group(&self) -> GroupKeys<'_>;
}

impl RunKeys for RsnGtk {
    fn group(&self) -> GroupKeys<'_> {
        GroupKeys {
            gtk: self,
            igtk: None,
        }
    }
}

impl RunKeys for Wpa3Keys {
    fn group(&self) -> GroupKeys<'_> {
        GroupKeys {
            gtk: &self.gtk,
            igtk: Some(&self.igtk),
        }
    }
}

/// A network that serves, as its steps need it.
pub(super) enum Serving<'m> {
    Open,
    Wpa2(GroupKeys<'m>),
    /// The exchanges compute with the credential.
    Wpa3(GroupKeys<'m>, &'m SaeCredential),
}

/// What a run owes before anything else, or what it lets the machine do.
pub(super) enum RunNow<'m, const CLIENTS: usize> {
    Act(ApAction<'static, CLIENTS>),
    /// Nothing until an input.
    Rest,
    /// Clients come, stay and leave.
    Serving(Serving<'m>),
    /// Clients leave.
    Stopping(StoppingRun<'m>),
}

/// The step of a protected run, and its keys while it serves.
pub(super) enum ProtectedNow<'m, K, const CLIENTS: usize> {
    Act(ApAction<'static, CLIENTS>),
    Rest,
    Serving(&'m K),
    Stopping(&'m mut ProtectedRun<K>, PortKey),
}

/// A run that stops, for the moment nothing of it is left but its key.
pub(super) enum StoppingRun<'m> {
    Open(&'m mut OpenRun),
    Wpa2(&'m mut ProtectedRun<RsnGtk>, PortKey),
    Wpa3(&'m mut ProtectedRun<Wpa3Keys>, PortKey),
}

impl OpenRun {
    pub(super) const fn phase(self) -> Phase {
        match self {
            Self::Idle => Phase::Idle,
            Self::Opening => Phase::Starting,
            Self::Serving => Phase::Serving,
            Self::Stopping => Phase::Stopping,
            Self::Ended => Phase::Ended,
        }
    }
}

impl<K> ProtectedRun<K> {
    pub(super) const fn phase(&self) -> Phase {
        match self {
            Self::Idle => Phase::Idle,
            Self::Keyed(_, Keyed::Install | Keyed::KeyOut | Keyed::Opening) => Phase::Starting,
            Self::Keyed(_, Keyed::Serving) => Phase::Serving,
            Self::Stopping(_) => Phase::Stopping,
            Self::Ended => Phase::Ended,
        }
    }

    /// Begin a run with the keys `draw` gives.
    pub(super) fn start(
        &mut self,
        draw: impl FnOnce() -> Result<K, RandomRefused>,
    ) -> Result<(), ApStartRefused> {
        if self.phase() != Phase::Idle {
            return Err(ApStartRefused::Serving);
        }
        *self = Self::Keyed(
            draw().map_err(|RandomRefused| ApStartRefused::NoRandom)?,
            Keyed::Install,
        );
        Ok(())
    }

    /// Begin its stop: the run's secrets erase, and its group key comes off
    /// when nobody is left.
    pub(super) fn stop(&mut self) -> Result<(), ApNotServing> {
        let key = match self {
            Self::Keyed(_, Keyed::Install) => PortKey::None,
            Self::Keyed(_, Keyed::KeyOut) => PortKey::Writing,
            Self::Keyed(_, Keyed::Opening | Keyed::Serving) => PortKey::Installed,
            Self::Idle | Self::Stopping(_) | Self::Ended => return Err(ApNotServing),
        };
        *self = Self::Stopping(key);
        Ok(())
    }

    /// The write or the removal of the group key ended.
    pub(super) const fn key_ended(&mut self) {
        match self {
            Self::Keyed(_, step @ Keyed::KeyOut) => *step = Keyed::Opening,
            Self::Stopping(key) => *key = key.ended(),
            Self::Idle | Self::Keyed(..) | Self::Ended => {}
        }
    }

    /// Every client left and nothing is on its way: what is left of the run,
    /// handed out; `None` while its key's write or removal runs.
    pub(super) fn cleared<const CLIENTS: usize>(
        &mut self,
        key: PortKey,
    ) -> Option<ApAction<'static, CLIENTS>> {
        match key {
            PortKey::None => {
                *self = Self::Idle;
                Some(ApAction::Notify(ApNotice::Stopped))
            }
            PortKey::Installed => {
                *self = Self::Stopping(PortKey::Removing);
                Some(ApAction::RemoveGroupKey)
            }
            PortKey::Writing | PortKey::Removing => None,
        }
    }
}

impl<K: RunKeys> ProtectedRun<K> {
    /// What the run owes now, handed out.
    pub(super) fn now<const CLIENTS: usize>(&mut self) -> ProtectedNow<'_, K, CLIENTS> {
        match self {
            Self::Idle | Self::Keyed(_, Keyed::KeyOut) => ProtectedNow::Rest,
            Self::Keyed(keys, step @ Keyed::Install) => {
                *step = Keyed::KeyOut;
                let gtk = keys.group().gtk;
                ProtectedNow::Act(ApAction::InstallGroupKey {
                    key_id: gtk.key_id(),
                    key: gtk.install_key(),
                })
            }
            Self::Keyed(_, step @ Keyed::Opening) => {
                *step = Keyed::Serving;
                ProtectedNow::Act(ApAction::Notify(ApNotice::Started))
            }
            Self::Keyed(keys, Keyed::Serving) => ProtectedNow::Serving(keys),
            &mut Self::Stopping(key) => ProtectedNow::Stopping(self, key),
            Self::Ended => {
                *self = Self::Idle;
                ProtectedNow::Act(ApAction::Notify(ApNotice::Stopped))
            }
        }
    }
}

impl Security {
    pub(super) const fn phase(&self) -> Phase {
        match self {
            Self::Open(run) => run.phase(),
            Self::Wpa2 { run, .. } => run.phase(),
            Self::Wpa3 { run, .. } => run.phase(),
        }
    }

    /// What admits a client now: nothing unless the network serves.
    pub(super) const fn admission<'m, const EXCHANGES: usize>(
        &'m self,
        exchanges: &'m mut SaeResponder<EXCHANGES>,
        pmksa: &'m mut PmksaCache<IndividualAddress, SaePwe>,
    ) -> Option<Admission<'m, EXCHANGES>> {
        match self {
            Self::Open(OpenRun::Serving) => Some(Admission::Open),
            Self::Wpa2 {
                pmk,
                run: ProtectedRun::Keyed(_, Keyed::Serving),
            } => Some(Admission::Wpa2(pmk)),
            Self::Wpa3 {
                run: ProtectedRun::Keyed(Wpa3Keys { tokens, .. }, Keyed::Serving),
                ..
            } => Some(Admission::Wpa3 {
                pmksa,
                exchanges,
                tokens,
            }),
            Self::Open(_) | Self::Wpa2 { .. } | Self::Wpa3 { .. } => None,
        }
    }

    /// Whether the network protects its links, as its Privacy bit says.
    pub(super) const fn policy(&self) -> ApSecurityPolicy {
        match self {
            Self::Open(_) => ApSecurityPolicy::Open,
            Self::Wpa2 { .. } => ApSecurityPolicy::Wpa2Personal,
            Self::Wpa3 { .. } => ApSecurityPolicy::Wpa3Personal,
        }
    }

    /// What the run owes now, handed out.
    pub(super) fn now<const CLIENTS: usize>(&mut self) -> RunNow<'_, CLIENTS> {
        match self {
            Self::Open(run) => match run {
                OpenRun::Idle => RunNow::Rest,
                OpenRun::Opening => {
                    *run = OpenRun::Serving;
                    RunNow::Act(ApAction::Notify(ApNotice::Started))
                }
                OpenRun::Serving => RunNow::Serving(Serving::Open),
                OpenRun::Stopping => RunNow::Stopping(StoppingRun::Open(run)),
                OpenRun::Ended => {
                    *run = OpenRun::Idle;
                    RunNow::Act(ApAction::Notify(ApNotice::Stopped))
                }
            },
            Self::Wpa2 { run, .. } => match run.now() {
                ProtectedNow::Act(action) => RunNow::Act(action),
                ProtectedNow::Rest => RunNow::Rest,
                ProtectedNow::Serving(keys) => RunNow::Serving(Serving::Wpa2(keys.group())),
                ProtectedNow::Stopping(run, key) => RunNow::Stopping(StoppingRun::Wpa2(run, key)),
            },
            Self::Wpa3 { run, credential } => match run.now() {
                ProtectedNow::Act(action) => RunNow::Act(action),
                ProtectedNow::Rest => RunNow::Rest,
                ProtectedNow::Serving(keys) => {
                    RunNow::Serving(Serving::Wpa3(keys.group(), credential))
                }
                ProtectedNow::Stopping(run, key) => RunNow::Stopping(StoppingRun::Wpa3(run, key)),
            },
        }
    }
}

impl StoppingRun<'_> {
    /// Every client left and nothing is on its way: what is left of the run,
    /// handed out; `None` while its key's write or removal runs.
    pub(super) fn cleared<const CLIENTS: usize>(self) -> Option<ApAction<'static, CLIENTS>> {
        match self {
            Self::Open(run) => {
                *run = OpenRun::Idle;
                Some(ApAction::Notify(ApNotice::Stopped))
            }
            Self::Wpa2(run, key) => run.cleared(key),
            Self::Wpa3(run, key) => run.cleared(key),
        }
    }
}
