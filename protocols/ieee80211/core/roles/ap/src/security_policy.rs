//! The security an access point offers, the RSN element it advertises and
//! the association requests it admits.

use oer_protocols_ieee80211_core_security_rsn::{
    element::{ValidatedRsnElement, validate_rsn_element},
    frames::OwnedAssociationSecurityIes,
};
use oer_protocols_ieee80211_wire::ap::ApAssociationSecurityObservation;
use oer_protocols_ieee80211_wire::scan::{ElementList, ElementOccurrence, ElementPresence};
use oer_protocols_ieee80211_wire::security::{
    BssSecurityElements, LinkProtection, SppCapability,
    rsn::{
        Akm, AkmSuite, CipherSuite, RSN_GROUP_MANAGEMENT_ELEMENT_LEN, RSN_SINGLE_SUITE_ELEMENT_LEN,
        RSNXE_ONE_OCTET_LEN, RsnCapabilities, RsnExtendedCapabilities,
        rsn_group_management_element, rsn_single_suite_element, rsnx_element,
    },
};

/// The security an access point offers.
///
/// WPA2-Personal keeps the reviewed PSK profile without management frame
/// protection. WPA3-Personal follows the vendor's: SAE alone, with
/// management frame protection required, BIP-CMAC-128 as the group management
/// cipher, and both methods of the password element, which it announces by
/// the H2E bit of its RSNXE.
///
/// SOURCE: ESP-IDF `7b9cc1ac79f865983f59bb8ff3ff43eb74ff1dbe`
/// `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`
/// (`hostap_init`: `WIFI_AUTH_WPA3_PSK` selects `WPA_KEY_MGMT_SAE`, PMF
/// required, `WPA_CIPHER_AES_128_CMAC` for CCMP) and
/// `src/ap/wpa_auth_ie.c` (`wpa_own_rsn_capab`, `rsne_write_data`,
/// `wpa_write_rsnxe`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApSecurityPolicy {
    Open,
    Wpa2Personal,
    Wpa3Personal,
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

const WPA2_PERSONAL_ELEMENTS: BssSecurityElements =
    match BssSecurityElements::new(&AP_WPA2_PERSONAL_RSN_ELEMENT, &[]) {
        Some(elements) => elements,
        None => panic!("the RSN element is within a beacon's room for it"),
    };

/// RSN element of the WPA3-Personal access point: CCMP group and pairwise
/// ciphers, SAE, MFPC and MFPR, no PMKID and BIP-CMAC-128.
pub const AP_WPA3_PERSONAL_RSN_ELEMENT: [u8; RSN_GROUP_MANAGEMENT_ELEMENT_LEN] =
    rsn_group_management_element(
        CipherSuite::CCMP_128,
        CipherSuite::CCMP_128,
        AkmSuite::SAE,
        RsnCapabilities::NONE.with_mfpc(true).with_mfpr(true),
        CipherSuite::BIP_CMAC_128,
    );

/// RSNXE of an access point that offers SAE hash to element.
pub const AP_SAE_H2E_RSNX_ELEMENT: [u8; RSNXE_ONE_OCTET_LEN] =
    rsnx_element(RsnExtendedCapabilities::from_bytes([0]).with_sae_h2e(true));

const WPA3_PERSONAL_ELEMENTS: BssSecurityElements =
    match BssSecurityElements::new(&AP_WPA3_PERSONAL_RSN_ELEMENT, &AP_SAE_H2E_RSNX_ELEMENT) {
        Some(elements) => elements,
        None => panic!("the RSN element and the RSNXE are within a beacon's room for them"),
    };

/// The request asks for a security this access point does not offer, or
/// says it in elements that are none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct NotOffered;

impl ApSecurityPolicy {
    /// The data protection of the BSS.
    pub const fn link_protection(self) -> LinkProtection {
        match self {
            Self::Open => LinkProtection::Open,
            Self::Wpa2Personal | Self::Wpa3Personal => LinkProtection::Ccmp,
        }
    }

    /// The security elements the beacon, the probe response and EAPOL
    /// Message 3 carry; both are empty for an Open BSS.
    pub const fn advertisement(self) -> BssSecurityElements {
        match self {
            Self::Open => BssSecurityElements::OPEN,
            Self::Wpa2Personal => WPA2_PERSONAL_ELEMENTS,
            Self::Wpa3Personal => WPA3_PERSONAL_ELEMENTS,
        }
    }
}

/// Whether `request` lists its elements whole and names no legacy WPA, as
/// each security here asks first.
fn legible(request: &ApAssociationSecurityObservation<'_>) -> bool {
    request.information_elements == ElementList::Complete
        && request.legacy_wpa == ElementPresence::Absent
}

/// Admit `request` to an Open BSS: only one without Privacy, RSN element or
/// RSNXE. A request that is able to protect is not silently downgraded.
pub(crate) fn admit_open(request: &ApAssociationSecurityObservation<'_>) -> Result<(), NotOffered> {
    (legible(request)
        && !request.privacy()
        && request.rsn_ie == ElementOccurrence::Absent
        && request.rsnxe == ElementOccurrence::Absent)
        .then_some(())
        .ok_or(NotOffered)
}

/// The RSN elements of a request to a protected BSS.
struct RsnRequest<'a> {
    rsn: ValidatedRsnElement,
    /// Empty when the request has none.
    rsnxe: &'a [u8],
}

impl<'a> RsnRequest<'a> {
    /// The elements of `request`, whole and once each, over CCMP.
    fn of(request: &ApAssociationSecurityObservation<'a>) -> Result<Self, NotOffered> {
        if !legible(request) {
            return Err(NotOffered);
        }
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
        Ok(Self { rsn, rsnxe })
    }

    /// The request's exact elements, which Message 2 repeats.
    fn elements(&self) -> Result<OwnedAssociationSecurityIes, NotOffered> {
        OwnedAssociationSecurityIes::try_copy(self.rsn.owned(), self.rsnxe).map_err(|_| NotOffered)
    }
}

/// Admit `request` to a WPA2-Personal BSS: PSK over CCMP without required
/// management frame protection and without a PMKID, as it caches none. The
/// request's exact RSN elements.
pub(crate) fn admit_psk(
    request: &ApAssociationSecurityObservation<'_>,
) -> Result<OwnedAssociationSecurityIes, NotOffered> {
    let request = RsnRequest::of(request)?;
    if request.rsn.management_frame_protection().required()
        || request.rsn.pmkid_count() != 0
        || request.rsn.lists_akm(Akm::Psk) != Ok(true)
    {
        return Err(NotOffered);
    }
    request.elements()
}

/// What a request to a WPA3-Personal BSS says beside its admission.
#[derive(Debug)]
pub(crate) struct SaeRequest {
    pub ies: OwnedAssociationSecurityIes,
    pub rsn: ValidatedRsnElement,
    /// The RSNXE announces hash to element.
    pub sae_h2e: bool,
}

/// Admit `request` to a WPA3-Personal BSS: SAE over CCMP, able to protect its
/// management frames. Whether a PMKSA stands for it is the caller's.
pub(crate) fn admit_sae(
    request: &ApAssociationSecurityObservation<'_>,
) -> Result<SaeRequest, NotOffered> {
    let request = RsnRequest::of(request)?;
    if !request.rsn.management_frame_protection().capable()
        || request.rsn.lists_akm(Akm::Sae) != Ok(true)
    {
        return Err(NotOffered);
    }
    Ok(SaeRequest {
        ies: request.elements()?,
        sae_h2e: match *request.rsnxe {
            [_, _, first, ..] => RsnExtendedCapabilities::from_bytes([first]).sae_h2e(),
            _ => false,
        },
        rsn: request.rsn,
    })
}

#[cfg(test)]
mod tests;
