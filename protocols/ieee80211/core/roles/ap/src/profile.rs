//! The network an access point serves: its name, its security, its channel
//! and its clients' number.

use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_contracts_lower_mac::ActiveChannel;
use oer_protocols_ieee80211_core_security_rsn::Pmk;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::SaeCredential;
use oer_protocols_ieee80211_wire::ap::profile::ApChannelError;
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::ssid::Ssid;
use oer_protocols_ieee80211_wire::tsf::BeaconInterval;

use crate::security_policy::ApSecurityPolicy;

/// How the network protects its links. Secrets erase themselves on drop.
pub enum ApSecurity {
    Open,
    Wpa2Personal {
        pmk: Pmk,
    },
    /// The password and its token for the network's name, derived with it.
    Wpa3Personal {
        credential: SaeCredential,
    },
}

impl ApSecurity {
    /// What the network offers.
    pub const fn policy(&self) -> ApSecurityPolicy {
        match self {
            Self::Open => ApSecurityPolicy::Open,
            Self::Wpa2Personal { .. } => ApSecurityPolicy::Wpa2Personal,
            Self::Wpa3Personal { .. } => ApSecurityPolicy::Wpa3Personal,
        }
    }
}

/// How many clients a network admits: one to the `CLIENTS` places the access
/// point has.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApClientLimit<const CLIENTS: usize>(Length<CLIENTS>);

/// A limit outside one to the access point's places.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ApClientLimitError {
    pub limit: usize,
}

impl<const CLIENTS: usize> ApClientLimit<CLIENTS> {
    /// Every place.
    pub const ALL: Self = Self(Length::constant::<CLIENTS>());

    /// The limit `limit`.
    ///
    /// # Errors
    ///
    /// It is zero or more than `CLIENTS`.
    pub const fn new(limit: usize) -> Result<Self, ApClientLimitError> {
        match Length::new(limit) {
            Ok(places) if limit != 0 => Ok(Self(places)),
            Ok(_) | Err(_) => Err(ApClientLimitError { limit }),
        }
    }

    pub const fn get(self) -> usize {
        self.0.get()
    }
}

/// The network: what the application chooses of it.
///
/// It is on a channel where one may begin to transmit, which no other channel says of itself:
/// ```compile_fail,E0308
/// use oer_protocols_ieee80211_contracts_lower_mac::SupportedChannel;
/// use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
/// fn goes_to<K>(profile: &mut ApProfile<K, 4>, channel: SupportedChannel<K>) {
///     profile.channel = channel;
/// }
/// ```
/// ```
/// use oer_protocols_ieee80211_contracts_lower_mac::ActiveChannel;
/// use oer_protocols_ieee80211_core_roles_ap::profile::ApProfile;
/// fn goes_to<K>(profile: &mut ApProfile<K, 4>, channel: ActiveChannel<K>) {
///     profile.channel = channel;
/// }
/// ```
pub struct ApProfile<K, const CLIENTS: usize> {
    pub ssid: Ssid,
    pub security: ApSecurity,
    pub channel: ActiveChannel<K>,
    pub beacon_interval: BeaconInterval,
    /// Every how many beacons one announces group traffic.
    pub dtim_period: DtimPeriod,
    pub limit: ApClientLimit<CLIENTS>,
}

impl<K, const CLIENTS: usize> core::fmt::Debug for ApProfile<K, CLIENTS> {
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
    /// The access point's advertisement cannot be sent on the channel.
    Channel(ApChannelError),
    /// The access point advertises no basic rate that the channel's band has: it has none for its
    /// own frames.
    NoBasicRate,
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
