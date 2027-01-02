//! The station's two rights to the channel, each with the arbiter's place or with what it was given for
//! it: nothing of either is anywhere else, and each end that the arbiter tells brings the place back.
//!
//! The arbiter answers in the call, so a right is never between two forms behind one.

use core::mem;

use oer_portable_time_values::{Duration, Instant};
use oer_protocols_ieee80211_contracts_lower_mac::InstanceChannel;
use oer_protocols_ieee80211_core_arbiter::{
    Absence, AbsencePlace, Arbiter, InTheWay, LeasePlace, NoRun, NotThere, Refusal, Stay, Visit,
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
pub(super) enum LeaseRight<'id, C, Path: PoolPath> {
    Home(LeasePlace<'id, Path>),
    Visits(Visit<'id, C, Path>),
    Stays(Stay<'id, Path>),
    /// It was given back, and the arbiter has yet to end it.
    Returning,
}

impl<'id, C: InstanceChannel, Path: PoolPath> LeaseRight<'id, C, Path> {
    /// Ask for a visit of `channel`. Granted, it says the channel of the access point beside us.
    pub(super) fn visit(
        &mut self,
        arbiter: &mut Arbiter<'id, C, Path>,
        now: Instant,
        (channel, dwell): (C, Duration),
    ) -> Asked<Option<C>, NoRun> {
        let (right, asked) = match mem::replace(self, Self::Returning) {
            Self::Home(place) => match arbiter.visit(now, channel, dwell, place) {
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
        arbiter: &mut Arbiter<'id, C, Path>,
        now: Instant,
        channel: C,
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

    /// What of the arbiter's is in the way of a sleep by this lease.
    pub(super) fn in_the_way(&self, arbiter: &Arbiter<'id, C, Path>) -> Option<InTheWay> {
        match self {
            Self::Stays(home) => arbiter.in_the_way(home),
            Self::Home(_) | Self::Visits(_) | Self::Returning => Some(InTheWay::NotThere),
        }
    }

    pub(super) fn give_back(&mut self, arbiter: &mut Arbiter<'id, C, Path>) -> Gives {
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

impl<C: InstanceChannel, Path: PoolPath> LeaseRight<'_, C, Path> {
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
    /// The radio sleeps on the link's channel, or is to: a frame that is given for it wakes it.
    Asleep,
    /// It was given back, and the arbiter has yet to end it.
    Returning,
}

impl<'id, Path: PoolPath> AbsenceRight<'id, Path> {
    /// Ask for an absence on `channel` from the stay that `lease` is.
    pub(super) fn ask<C: InstanceChannel>(
        &mut self,
        arbiter: &mut Arbiter<'id, C, Path>,
        now: Instant,
        (channel, dwell): (C, Duration),
        lease: &LeaseRight<'id, C, Path>,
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

    /// Have the radio sleep from `now` on until `back`, by the stay that `lease` is.
    pub(super) fn sleep<C: InstanceChannel>(
        &mut self,
        arbiter: &mut Arbiter<'id, C, Path>,
        now: Instant,
        back: Instant,
        lease: &LeaseRight<'id, C, Path>,
    ) -> Asked<(), InTheWay> {
        let LeaseRight::Stays(home) = lease else {
            return Asked::Out;
        };
        let (right, asked) = match mem::replace(self, Self::Returning) {
            Self::Home(place) => match arbiter.sleep(now, back, home, place) {
                Ok(()) => (Self::Asleep, Asked::Granted(())),
                Err((why, place)) => (Self::Home(place), Asked::Refused(why)),
            },
            right => (right, Asked::Out),
        };
        *self = right;
        asked
    }

    /// The access point heard that the station leaves for it.
    pub(super) fn ready<C: InstanceChannel>(&self, arbiter: &mut Arbiter<'id, C, Path>) {
        match self {
            Self::Away(absence) => arbiter.ready(absence),
            // It ended meanwhile, and nothing waits for the word.
            Self::Home(_) | Self::Asleep | Self::Returning => {}
        }
    }

    pub(super) fn give_back<C: InstanceChannel>(
        &mut self,
        arbiter: &mut Arbiter<'id, C, Path>,
    ) -> Gives {
        match mem::replace(self, Self::Returning) {
            Self::Home(place) => {
                *self = Self::Home(place);
                return Gives::Home;
            }
            // It is on the link's channel: what goes there wakes it, and nobody waits for its end.
            Self::Asleep => {
                *self = Self::Asleep;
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
            Self::Home(_) | Self::Asleep | Self::Returning => None,
        }
    }
}
