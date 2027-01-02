//! The network an access point serves: its name, its security and its clients' number.

use oer_portable_values_bounded::Length;
use oer_protocols_ieee80211_core_security_rsn::Pmk;
use oer_protocols_ieee80211_core_security_rsn::sae::computation::SaeCredential;
use oer_protocols_ieee80211_wire::beacon::DtimPeriod;
use oer_protocols_ieee80211_wire::security::transition::PersonalTransition;
use oer_protocols_ieee80211_wire::ssid::Ssid;

use crate::security_policy::{ApSecurityPolicy, RsnOverriding};

/// How the network protects its links. Secrets erase themselves on drop.
///
/// The word [`PersonalTransition::Over`] is the application's alone to give, of a network of which it knows that each
/// access point has WPA3: a station that hears it joins none by a pre-shared key any more, whatever access
/// point it meets (Wi-Fi Alliance, WPA3 Specification 4.0, 9.2). An access point that says it may serve a pre-shared key itself.
pub enum ApSecurity {
    Open,
    Wpa2 {
        pmk: Pmk,
    },
    /// The PMK of the pre-shared key, and the password with its token for the network's name: a
    /// client joins by either.
    Wpa2AndWpa3 {
        pmk: Pmk,
        credential: SaeCredential,
        /// What a client that came by SAE is told of the whole network.
        transition: PersonalTransition,
        /// How the network shows both.
        overriding: RsnOverriding,
    },
    /// The password and its token for the network's name, derived with it.
    Wpa3 {
        credential: SaeCredential,
        /// The same.
        transition: PersonalTransition,
    },
}

impl ApSecurity {
    fn duplicate(&self) -> Self {
        match self {
            Self::Open => Self::Open,
            Self::Wpa2 { pmk } => Self::Wpa2 {
                pmk: pmk.duplicate(),
            },
            Self::Wpa2AndWpa3 {
                pmk,
                credential,
                transition,
                overriding,
            } => Self::Wpa2AndWpa3 {
                pmk: pmk.duplicate(),
                credential: credential.duplicate(),
                transition: *transition,
                overriding: *overriding,
            },
            Self::Wpa3 {
                credential,
                transition,
            } => Self::Wpa3 {
                credential: credential.duplicate(),
                transition: *transition,
            },
        }
    }

    /// What the network offers.
    pub const fn policy(&self) -> ApSecurityPolicy {
        match self {
            Self::Open => ApSecurityPolicy::Open,
            Self::Wpa2 { .. } => ApSecurityPolicy::Wpa2,
            Self::Wpa2AndWpa3 { overriding, .. } => ApSecurityPolicy::Wpa2AndWpa3(*overriding),
            Self::Wpa3 { .. } => ApSecurityPolicy::Wpa3,
        }
    }
}

/// How a network of ours shows that it has WPA3.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Shown {
    /// What a client that came by SAE is told of the whole network. The word
    /// [`Over`](PersonalTransition::Over) is the application's alone to give ([`ApSecurity`]).
    pub transition: PersonalTransition,
    /// How it shows the pre-shared key and SAE, where it has both.
    pub overriding: RsnOverriding,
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

/// The network: what the application chooses of it. On which channel it runs, and how often it sends a
/// beacon, is said at its start ([`AccessPoint::start`](crate::machine::AccessPoint::start)).
pub struct ApProfile<const CLIENTS: usize> {
    pub ssid: Ssid,
    pub security: ApSecurity,
    /// Every how many beacons one announces group traffic.
    pub dtim_period: DtimPeriod,
    pub limit: ApClientLimit<CLIENTS>,
}

impl<const CLIENTS: usize> ApProfile<CLIENTS> {
    /// A second owner of the same, with its secrets.
    pub fn duplicate(&self) -> Self {
        Self {
            ssid: self.ssid,
            security: self.security.duplicate(),
            dtim_period: self.dtim_period,
            limit: self.limit,
        }
    }
}

impl<const CLIENTS: usize> core::fmt::Debug for ApProfile<CLIENTS> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ApProfile")
            .field("ssid", &self.ssid)
            .field("security", &self.security.policy())
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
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
