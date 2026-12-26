//! The station's two rights to the channel, each with the arbiter's place or with what it was given for
//! it: nothing of either is anywhere else, and each end that the arbiter tells brings the place back.
//!
//! The arbiter answers in the call, so a right is never between two forms behind one.

use core::mem;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::{Ieee80211Capabilities, SupportedChannel};
use oer_protocols_ieee80211_core_arbiter::{
    Absence, AbsencePlace, Arbiter, LeasePlace, NoRun, NotThere, Purpose, Refusal, Stay, Visit,
};
use oer_protocols_radio_contracts_installation::PoolPath;

/// What came of asking for a lease.
pub(super) enum Asked<G, R> {
    Granted(G),
    Refused(R),
    /// Nothing was asked: the place is not home, and the arbiter's notice brings it.
    Out,
}

/// What came of giving a lease back.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Gives {
    /// The place is home already.
    Home,
    /// The arbiter's notice brings it.
    Awaits,
}

/// The right to a primary lease.
pub(super) enum LeaseRight<'id, K, Path: PoolPath> {
    Home(LeasePlace<'id, Path>),
    Visits(Visit<'id, K, Path>),
    Stays(Stay<'id, Path>),
    /// It was given back, and the arbiter has yet to end it.
    Returning,
}

impl<'id, K: Ieee80211Capabilities, Path: PoolPath> LeaseRight<'id, K, Path> {
    /// Ask for a visit of `channel`. Granted, it says the channel of the access point beside us.
    pub(super) fn visit(
        &mut self,
        arbiter: &mut Arbiter<'id, K, Path>,
        now: Instant,
        (channel, dwell): (SupportedChannel<K>, Duration),
    ) -> Asked<Option<SupportedChannel<K>>, NoRun> {
        let (right, asked) = match mem::replace(self, Self::Returning) {
            Self::Home(place) => match arbiter.visit(now, channel, Purpose::Scan, dwell, place) {
                Ok(visit) => {
                    let beside = visit.access_point();
                    (Self::Visits(visit), Asked::Granted(beside))
                }
                Err((refusal, place)) => (Self::Home(place), Asked::Refused(refusal)),
            },
            right => (right, Asked::Out),
        };
        *self = right;
        asked
    }

    /// Ask for the channel of a network that the station joins.
    pub(super) fn join(
        &mut self,
        arbiter: &mut Arbiter<'id, K, Path>,
        now: Instant,
        channel: SupportedChannel<K>,
    ) -> Asked<(), Refusal> {
        let (right, asked) = match mem::replace(self, Self::Returning) {
            Self::Home(place) => match arbiter.join(now, channel, place) {
                Ok(stay) => (Self::Stays(stay), Asked::Granted(())),
                Err((refusal, place)) => (Self::Home(place), Asked::Refused(refusal)),
            },
            right => (right, Asked::Out),
        };
        *self = right;
        asked
    }

    pub(super) fn give_back(&mut self, arbiter: &mut Arbiter<'id, K, Path>) -> Gives {
        match mem::replace(self, Self::Returning) {
            Self::Home(place) => {
                *self = Self::Home(place);
                return Gives::Home;
            }
            Self::Visits(visit) => arbiter.visited(visit),
            Self::Stays(stay) => arbiter.leave(stay),
            Self::Returning => {}
        }
        Gives::Awaits
    }
}

impl<K, Path: PoolPath> LeaseRight<'_, K, Path> {
    /// Until when a visit may listen from which the port comes home by itself.
    pub(super) const fn back(&self) -> Option<Instant> {
        match self {
            Self::Visits(visit) => visit.back(),
            Self::Home(_) | Self::Stays(_) | Self::Returning => None,
        }
    }
}

/// The right to an absence from the stay.
pub(super) enum AbsenceRight<'id, Path: PoolPath> {
    Home(AbsencePlace<'id, Path>),
    Away(Absence<'id, Path>),
    /// It was given back, and the arbiter has yet to end it.
    Returning,
}

impl<'id, Path: PoolPath> AbsenceRight<'id, Path> {
    /// Ask for an absence on `channel` from the stay that `lease` is.
    pub(super) fn ask<K: Ieee80211Capabilities>(
        &mut self,
        arbiter: &mut Arbiter<'id, K, Path>,
        now: Instant,
        (channel, dwell): (SupportedChannel<K>, Duration),
        lease: &LeaseRight<'id, K, Path>,
    ) -> Asked<(), NotThere> {
        let LeaseRight::Stays(home) = lease else {
            return Asked::Out;
        };
        let (right, asked) = match mem::replace(self, Self::Returning) {
            Self::Home(place) => match arbiter.absence(now, channel, dwell, home, place) {
                Ok(absence) => (Self::Away(absence), Asked::Granted(())),
                Err((refusal, place)) => (Self::Home(place), Asked::Refused(refusal)),
            },
            right => (right, Asked::Out),
        };
        *self = right;
        asked
    }

    /// The access point heard that the station leaves for it.
    pub(super) fn ready<K: Ieee80211Capabilities>(&self, arbiter: &mut Arbiter<'id, K, Path>) {
        match self {
            Self::Away(absence) => arbiter.ready(absence),
            // It ended meanwhile, and nothing waits for the word.
            Self::Home(_) | Self::Returning => {}
        }
    }

    pub(super) fn give_back<K: Ieee80211Capabilities>(
        &mut self,
        arbiter: &mut Arbiter<'id, K, Path>,
    ) -> Gives {
        match mem::replace(self, Self::Returning) {
            Self::Home(place) => {
                *self = Self::Home(place);
                return Gives::Home;
            }
            Self::Away(absence) => arbiter.stays(absence),
            Self::Returning => {}
        }
        Gives::Awaits
    }

    /// Whether the station takes none, so that its radio is on the link's channel and stays there.
    pub(super) const fn is_home(&self) -> bool {
        matches!(self, Self::Home(_))
    }

    /// Until when it may listen there.
    pub(super) const fn back(&self) -> Option<Instant> {
        match self {
            Self::Away(absence) => Some(absence.back()),
            Self::Home(_) | Self::Returning => None,
        }
    }
}
