//! The security an access point offers, the RSN element it advertises and
//! the association requests it admits.

use oer_protocols_ieee80211_core_security_rsn::{
    element::validate_rsn_element, frames::OwnedAssociationSecurityIes,
};
use oer_protocols_ieee80211_wire::ap::ApAssociationSecurityObservation;
use oer_protocols_ieee80211_wire::scan::{ElementList, ElementOccurrence, ElementPresence};
use oer_protocols_ieee80211_wire::security::{
    BssSecurityElements, LinkProtection, SppCapability,
    rsn::{
        Akm, AkmSuite, CipherSuite, RSN_SINGLE_SUITE_ELEMENT_LEN, RsnCapabilities,
        rsn_single_suite_element,
    },
};

/// The security an access point offers.
///
/// WPA2-Personal keeps the reviewed PSK profile without management frame
/// protection. WPA3-Personal is not offered until this crate serves SAE.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApSecurityPolicy {
    Open,
    Wpa2Personal,
}

/// RSN element of the WPA2-Personal access point: CCMP group and pairwise
/// ciphers, PSK, no capabilities. It advertises no SPP A-MSDU, so a client
/// that requires it is refused and a merely capable one takes ordinary CCMP.
pub const AP_WPA2_PERSONAL_RSN_ELEMENT: [u8; RSN_SINGLE_SUITE_ELEMENT_LEN] =
    rsn_single_suite_element(
        CipherSuite::CCMP_128,
        CipherSuite::CCMP_128,
        AkmSuite::PSK,
        RsnCapabilities::NONE,
    );

/// What an admitted association request negotiates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum AdmittedSecurity {
    Open,
    /// PSK over CCMP; the request's exact RSN elements, which Message 2
    /// repeats.
    Psk(OwnedAssociationSecurityIes),
}

/// The request asks for a security this access point does not offer, or
/// says it in elements that are none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NotOffered;

impl ApSecurityPolicy {
    /// The data protection of the BSS.
    pub const fn link_protection(self) -> LinkProtection {
        match self {
            Self::Open => LinkProtection::Open,
            Self::Wpa2Personal => LinkProtection::Ccmp,
        }
    }

    /// The security elements the beacon, the probe response and EAPOL
    /// Message 3 carry; both are empty for an Open BSS.
    pub const fn advertisement(self) -> BssSecurityElements {
        match self {
            Self::Open => BssSecurityElements::OPEN,
            Self::Wpa2Personal => BssSecurityElements {
                rsne: &AP_WPA2_PERSONAL_RSN_ELEMENT,
                rsnxe: &[],
            },
        }
    }

    /// The security `request` negotiates with this BSS.
    ///
    /// An Open BSS admits only a request without Privacy, RSN element or
    /// RSNXE: a request that is able to protect is not silently downgraded.
    /// WPA2-Personal admits PSK without required management frame protection
    /// and without a PMKID, as it caches none.
    pub(crate) fn admit(
        self,
        request: ApAssociationSecurityObservation<'_>,
    ) -> Result<AdmittedSecurity, NotOffered> {
        if request.information_elements == ElementList::Truncated
            || request.legacy_wpa == ElementPresence::Present
        {
            return Err(NotOffered);
        }
        match self {
            Self::Open => (!request.privacy()
                && request.rsn_ie == ElementOccurrence::Absent
                && request.rsnxe == ElementOccurrence::Absent)
                .then_some(AdmittedSecurity::Open)
                .ok_or(NotOffered),
            Self::Wpa2Personal => admit_psk(request).map(AdmittedSecurity::Psk),
        }
    }
}

fn admit_psk(
    request: ApAssociationSecurityObservation<'_>,
) -> Result<OwnedAssociationSecurityIes, NotOffered> {
    let (true, ElementOccurrence::Once(rsn_ie)) = (request.privacy(), request.rsn_ie) else {
        return Err(NotOffered);
    };
    let rsnxe = match request.rsnxe {
        ElementOccurrence::Absent => &[][..],
        ElementOccurrence::Once(rsnxe) => rsnxe,
        ElementOccurrence::Repeated => return Err(NotOffered),
    };
    let rsn = validate_rsn_element(rsn_ie).map_err(|_| NotOffered)?;
    // The BSS announces no SPP: a client that requires it, or contradicts
    // itself about it, has no mode here.
    if !matches!(
        SppCapability::from_rsn(rsn.capabilities()),
        Ok(SppCapability::NotCapable | SppCapability::Capable)
    ) {
        return Err(NotOffered);
    }
    if rsn.management_frame_protection().required()
        || rsn.pmkid_count() != 0
        || rsn.lists_akm(Akm::Psk) != Ok(true)
    {
        return Err(NotOffered);
    }
    OwnedAssociationSecurityIes::try_copy(rsn.owned(), rsnxe).map_err(|_| NotOffered)
}

#[cfg(test)]
mod tests;
