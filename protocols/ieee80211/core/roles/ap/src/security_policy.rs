//! The security an access point offers, the RSN element it advertises and
//! the association requests it admits.

use oer_protocols_ieee80211_core_security_rsn::{
    authenticator::RsnApSuite,
    element::{ValidatedRsnElement, validate_rsn_element},
    frames::OwnedAssociationSecurityIes,
};
use oer_protocols_ieee80211_wire::ap::ApAssociationSecurityObservation;
use oer_protocols_ieee80211_wire::frame::FrameProtection;
use oer_protocols_ieee80211_wire::scan::{ElementList, ElementOccurrence, ElementPresence};
use oer_protocols_ieee80211_wire::security::{
    BssSecurityElements, LinkProtection,
    rsn::{
        Akm, AkmSuite, CipherSuite, RSN_GROUP_MANAGEMENT_ELEMENT_LEN, RSN_TRANSITION_ELEMENT_LEN,
        RsnCapabilities, RsnExtendedCapabilities, RsnxElement, rsn_group_management_element,
        rsn_transition_element, rsnx_capabilities, rsnx_element,
    },
};

/// The security an access point offers.
///
/// WPA2 is the pre-shared key, and the network says that it is able to protect management frames
/// and asks nobody to: an association protects them where the client is able to, and one that is
/// not joins as before. WPA2 and WPA3 at once is the transition mode of the Wi-Fi Alliance's WPA3
/// Specification 4.0, 2.3: the pre-shared key, by SHA-256 too, and SAE, of one password. The network
/// is able to protect management frames, and who comes by SAE has to be. WPA3 follows the vendor's: SAE alone, with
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
    Wpa2,
    Wpa2AndWpa3,
    Wpa3,
}

/// RSN element of the WPA2 access point: CCMP group and pairwise
/// ciphers, PSK, MFPC without MFPR, no PMKID and BIP-CMAC-128. It advertises no SPP A-MSDU, neither here nor by an RSNXE, so
/// a capable client takes ordinary CCMP. The hardware opens and seals every protected frame of an
/// interface alike: an access point that advertised it would need one mode for all of its clients.
pub const AP_WPA2_RSN_ELEMENT: [u8; RSN_GROUP_MANAGEMENT_ELEMENT_LEN] =
    rsn_group_management_element(
        CipherSuite::CCMP_128,
        CipherSuite::CCMP_128,
        AkmSuite::PSK,
        RsnCapabilities::NONE.with_mfpc(true),
        CipherSuite::BIP_CMAC_128,
    );

const WPA2_ELEMENTS: BssSecurityElements = match BssSecurityElements::new(&AP_WPA2_RSN_ELEMENT, &[])
{
    Some(elements) => elements,
    None => panic!("the RSN element is within a beacon's room for it"),
};

/// RSN element of the WPA3 access point: CCMP group and pairwise
/// ciphers, SAE, MFPC and MFPR, no PMKID and BIP-CMAC-128.
pub const AP_WPA3_RSN_ELEMENT: [u8; RSN_GROUP_MANAGEMENT_ELEMENT_LEN] =
    rsn_group_management_element(
        CipherSuite::CCMP_128,
        CipherSuite::CCMP_128,
        AkmSuite::SAE,
        RsnCapabilities::NONE.with_mfpc(true).with_mfpr(true),
        CipherSuite::BIP_CMAC_128,
    );

/// RSN element of the access point of WPA2 and WPA3: CCMP group and pairwise ciphers, PSK, PSK by
/// SHA-256 and SAE, MFPC without MFPR, no PMKID and BIP-CMAC-128. The suites stand in the order of
/// hostapd's (`1d20147bd571ca6cc5d9d4a3ba1d5b17ec699d29` `src/ap/wpa_auth_ie.c`, `rsne_write_data`),
/// the oldest first. DEPARTURE: the vendor's names no PSK by SHA-256 (ESP-IDF
/// `b30ad8bac20b2d768f14438f5ccce8fe98412223` `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`,
/// `hostap_init`), which the document asks for (2.3).
pub const AP_WPA2_AND_WPA3_RSN_ELEMENT: [u8; RSN_TRANSITION_ELEMENT_LEN] = rsn_transition_element(
    CipherSuite::CCMP_128,
    CipherSuite::CCMP_128,
    [AkmSuite::PSK, AkmSuite::PSK_SHA256, AkmSuite::SAE],
    RsnCapabilities::NONE.with_mfpc(true),
    CipherSuite::BIP_CMAC_128,
);

/// RSNXE of an access point that offers SAE hash to element.
pub const AP_SAE_H2E_RSNX_ELEMENT: RsnxElement =
    rsnx_element(RsnExtendedCapabilities::from_bytes([0; 2]).with_sae_h2e(true));

const WPA3_ELEMENTS: BssSecurityElements =
    match BssSecurityElements::new(&AP_WPA3_RSN_ELEMENT, AP_SAE_H2E_RSNX_ELEMENT.as_bytes()) {
        Some(elements) => elements,
        None => panic!("the RSN element and the RSNXE are within a beacon's room for them"),
    };

const WPA2_AND_WPA3_ELEMENTS: BssSecurityElements = match BssSecurityElements::new(
    &AP_WPA2_AND_WPA3_RSN_ELEMENT,
    AP_SAE_H2E_RSNX_ELEMENT.as_bytes(),
) {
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
            Self::Wpa2 | Self::Wpa2AndWpa3 | Self::Wpa3 => LinkProtection::Ccmp,
        }
    }

    /// The security elements the beacon, the probe response and EAPOL
    /// Message 3 carry; both are empty for an Open BSS.
    pub const fn advertisement(self) -> BssSecurityElements {
        match self {
            Self::Open => BssSecurityElements::OPEN,
            Self::Wpa2 => WPA2_ELEMENTS,
            Self::Wpa2AndWpa3 => WPA2_AND_WPA3_ELEMENTS,
            Self::Wpa3 => WPA3_ELEMENTS,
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
    rsn: ValidatedRsnElement<'a>,
    /// Its octets, and those of the RSNXE.
    rsn_ie: &'a [u8],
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
        Ok(Self { rsn, rsn_ie, rsnxe })
    }

    /// The request's exact elements, which Message 2 repeats.
    fn elements(&self) -> Result<OwnedAssociationSecurityIes, NotOffered> {
        OwnedAssociationSecurityIes::try_copy(self.rsn_ie, self.rsnxe).map_err(|_| NotOffered)
    }
}

/// What a request by the pre-shared key says beside its admission.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct PskRequest {
    pub suite: RsnApSuite,
    pub ies: OwnedAssociationSecurityIes,
    /// The association protects its management frames as the client is able to: the access point is.
    pub management: FrameProtection,
}

impl PskRequest {
    /// `request` by `suite`, without a PMKID, as the access point caches none.
    fn of(request: &RsnRequest<'_>, suite: RsnApSuite) -> Result<Self, NotOffered> {
        if request.rsn.pmkids().next().is_some() {
            return Err(NotOffered);
        }
        Ok(Self {
            suite,
            ies: request.elements()?,
            management: if request.rsn.management_frame_protection().capable() {
                FrameProtection::Protected
            } else {
                FrameProtection::Unprotected
            },
        })
    }
}

/// Admit `request` to a WPA2 BSS: PSK over CCMP.
pub(crate) fn admit_psk(
    request: &ApAssociationSecurityObservation<'_>,
) -> Result<PskRequest, NotOffered> {
    let request = RsnRequest::of(request)?;
    if !request.rsn.lists_akm(Akm::Psk) {
        return Err(NotOffered);
    }
    PskRequest::of(&request, RsnApSuite::Psk)
}

/// What a request by SAE says beside its admission.
#[derive(Debug)]
pub(crate) struct SaeRequest<'a> {
    pub ies: OwnedAssociationSecurityIes,
    pub rsn: ValidatedRsnElement<'a>,
    /// The RSNXE announces hash to element.
    pub sae_h2e: bool,
}

impl<'a> SaeRequest<'a> {
    /// `request`, of a client that is able to protect its management frames.
    fn of(request: RsnRequest<'a>) -> Result<Self, NotOffered> {
        if !request.rsn.management_frame_protection().capable() {
            return Err(NotOffered);
        }
        Ok(Self {
            ies: request.elements()?,
            sae_h2e: rsnx_capabilities(request.rsnxe)
                .is_some_and(|capabilities| capabilities.sae_h2e()),
            rsn: request.rsn,
        })
    }
}

/// Admit `request` to a WPA3 BSS: SAE over CCMP, able to protect its
/// management frames. Whether a PMKSA stands for it is the caller's.
pub(crate) fn admit_sae<'a>(
    request: &ApAssociationSecurityObservation<'a>,
) -> Result<SaeRequest<'a>, NotOffered> {
    let request = RsnRequest::of(request)?;
    if !request.rsn.lists_akm(Akm::Sae) {
        return Err(NotOffered);
    }
    SaeRequest::of(request)
}

/// By which of the two a request to a BSS of WPA2 and WPA3 asks.
#[derive(Debug)]
pub(crate) enum PersonalRequest<'a> {
    Psk(PskRequest),
    Sae(SaeRequest<'a>),
}

/// Admit `request` to a BSS of WPA2 and WPA3: by the one suite that it names, on which the PMK
/// depends, so one that names several is refused.
pub(crate) fn admit_personal<'a>(
    request: &ApAssociationSecurityObservation<'a>,
) -> Result<PersonalRequest<'a>, NotOffered> {
    let request = RsnRequest::of(request)?;
    Ok(match request.rsn.sole_akm().ok_or(NotOffered)? {
        Akm::Psk => PersonalRequest::Psk(PskRequest::of(&request, RsnApSuite::Psk)?),
        Akm::PskSha256 => PersonalRequest::Psk(PskRequest::of(&request, RsnApSuite::PskSha256)?),
        Akm::Sae => PersonalRequest::Sae(SaeRequest::of(request)?),
    })
}

#[cfg(test)]
mod tests;
