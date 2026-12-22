//! The network an access point serves: its name, its security, its channel
//! and its clients' number.

use oer_protocols_ieee80211_core_security_rsn::Pmk;
use oer_protocols_ieee80211_wire::beacon::ApBeaconBuildError;
use oer_protocols_ieee80211_wire::channel::Channel;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::TimeUnits;

use crate::security_policy::ApSecurityPolicy;

/// How the network protects its links. Secrets erase themselves on drop.
pub enum ApSecurity {
    Open,
    Wpa2Personal { pmk: Pmk },
}

impl ApSecurity {
    /// What the network offers.
    pub const fn policy(&self) -> ApSecurityPolicy {
        match self {
            Self::Open => ApSecurityPolicy::Open,
            Self::Wpa2Personal { .. } => ApSecurityPolicy::Wpa2Personal,
        }
    }
}

/// How many clients a network admits: one to the `CLIENTS` places the access
/// point has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApClientLimit<const CLIENTS: usize>(usize);

/// A limit outside one to the access point's places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApClientLimitError {
    pub limit: usize,
}

impl<const CLIENTS: usize> ApClientLimit<CLIENTS> {
    /// Every place.
    pub const ALL: Self = Self(CLIENTS);

    /// The limit `limit`.
    ///
    /// # Errors
    ///
    /// It is zero or more than `CLIENTS`.
    pub const fn new(limit: usize) -> Result<Self, ApClientLimitError> {
        if limit == 0 || limit > CLIENTS {
            return Err(ApClientLimitError { limit });
        }
        Ok(Self(limit))
    }

    pub const fn get(self) -> usize {
        self.0
    }
}

/// The network: what the application chooses of it.
pub struct ApProfile<const CLIENTS: usize> {
    pub ssid: Ssid,
    pub security: ApSecurity,
    pub channel: Channel,
    pub beacon_interval: TimeUnits,
    /// Every how many beacons one announces group traffic.
    pub dtim_period: u8,
    pub limit: ApClientLimit<CLIENTS>,
}

impl<const CLIENTS: usize> core::fmt::Debug for ApProfile<CLIENTS> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ApProfile")
            .field("ssid", &self.ssid)
            .field("security", &self.security.policy())
            .field("channel", &self.channel)
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// Why a profile was not taken.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApProfileError {
    /// The access point serves its present network: it takes another once it
    /// told that it stopped.
    Serving,
    /// The beacon interval is zero.
    BeaconInterval,
    /// The beacon of this network cannot be written.
    Beacon(ApBeaconBuildError),
}

/// A profile the access point did not take: the same profile, which erases
/// its secrets when dropped, and why. Unless it serves, the access point has
/// no network then.
#[derive(Debug)]
pub struct ApProfileRefused<const CLIENTS: usize> {
    pub profile: ApProfile<CLIENTS>,
    pub reason: ApProfileError,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_one_to_the_places() {
        assert_eq!(ApClientLimit::<3>::ALL.get(), 3);
        assert_eq!(ApClientLimit::<3>::new(1).map(ApClientLimit::get), Ok(1));
        assert_eq!(ApClientLimit::<3>::new(3), Ok(ApClientLimit::ALL));
        for limit in [0, 4] {
            assert_eq!(
                ApClientLimit::<3>::new(limit),
                Err(ApClientLimitError { limit })
            );
        }
    }
}
