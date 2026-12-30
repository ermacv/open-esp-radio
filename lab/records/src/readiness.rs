//! Whether a stateful resource of the stand (a board, the router, the phone) can be
//! granted. Only the service changes it: a grant puts it in use, the end of
//! the lease starts its recovery, and only its driver's confirmation of an
//! end state its kind declares makes it ready again. The end of a lease alone
//! never does.
//!
//! Every grant and every recovery starts a new generation of the resource,
//! so a confirmation of an older one changes nothing.
//!
//! Whether a resource may be granted is apart from what it may put on the
//! air ([`Emission`]): a ready resource rests in the end state its driver
//! confirmed (a board's radio works only on its image's command; the router
//! with its access point down; the phone with nothing of ours on it); a resource in use radiates under its
//! lease's air claims; one recovering, or unavailable without a
//! confirmation that it cannot radiate, may radiate unknown to the stand and
//! closes the air to everyone else.

use serde::{Deserialize, Serialize};

use crate::claims::Claim;

/// The resource name of the lab router.
pub const ROUTER: &str = "router";
/// The resource name of the Wi-Fi radio of the lab's laptop, the service's host.
pub const LAPTOP: &str = "laptop";
/// The resource name of the lab's phone.
pub const PHONE: &str = "phone";

/// The resource name of the radio that observes the air and never sends.
pub const OBSERVER: &str = "air-observer";

/// The stateful resources that `stand` names: every board, and its router, its phone, its
/// laptop's radio and its observer where it has them.
pub fn resources(stand: &oer_lab_model::Stand) -> Vec<String> {
    stand
        .boards
        .iter()
        .map(|board| Claim::board(&board.mac).resource)
        .chain(stand.router.as_ref().map(|_| ROUTER.to_owned()))
        .chain(stand.phone.as_ref().map(|_| PHONE.to_owned()))
        .chain(
            stand
                .local_station
                .as_ref()
                .and_then(|station| station.interface.as_ref())
                .map(|_| LAPTOP.to_owned()),
        )
        .chain(stand.air_observer.as_ref().map(|_| OBSERVER.to_owned()))
        .collect()
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Readiness {
    /// Confirmed in an end state of its kind.
    Ready { generation: u64 },
    /// Granted to lease `lease`.
    InUse { lease: u64, generation: u64 },
    /// Its driver brings it to an end state; `lease` is the lease that left
    /// it, none after a restart or a return.
    Recovering { lease: Option<u64>, generation: u64 },
    /// No end state was confirmed: nobody is granted it until it is
    /// returned. `emission` is what its driver still confirmed of what it
    /// may put on the air.
    Unavailable {
        reason: String,
        emission: Emission,
        generation: u64,
    },
}

/// What a resource outside a lease may put on the air.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Emission {
    /// Its driver confirmed it cannot radiate.
    Quiet,
    /// Nothing is confirmed: it may radiate.
    Unknown,
}

impl Readiness {
    pub fn generation(&self) -> u64 {
        match self {
            Self::Ready { generation }
            | Self::InUse { generation, .. }
            | Self::Recovering { generation, .. }
            | Self::Unavailable { generation, .. } => *generation,
        }
    }

    /// Whether what the resource may put on the air is known: confirmed
    /// in its end state, under a lease whose air claims order it, or
    /// confirmed unable to radiate.
    pub fn emission_known(&self) -> bool {
        match self {
            Self::Ready { .. } | Self::InUse { .. } => true,
            Self::Recovering { .. } => false,
            Self::Unavailable { emission, .. } => *emission == Emission::Quiet,
        }
    }
}

#[cfg(test)]
mod tests;
