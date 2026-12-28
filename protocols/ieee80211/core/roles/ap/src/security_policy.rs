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
    BssSecurityElements, LinkProtection, OVERRIDING_CAPACITY,
    overriding::{RsnVariant, overriding_elements},
    rsn::{
        Akm, AkmSuite, CipherSuite, RSN_GROUP_MANAGEMENT_ELEMENT_LEN, RSN_SINGLE_SUITE_ELEMENT_LEN,
        RSN_TRANSITION_ELEMENT_LEN, RsnCapabilities, RsnExtendedCapabilities, RsnxElement,
        rsn_group_management_element, rsn_single_suite_element, rsn_transition_element,
        rsnx_capabilities, rsnx_element,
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
    Wpa2AndWpa3(RsnOverriding),
    Wpa3,
}

/// How a network of WPA2 and WPA3 shows both (Wi-Fi Alliance, WPA3 Specification 4.0).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnOverriding {
    /// In one RSN element: the transition mode (2.3).
    Without,
    /// The pre-shared key alone in the RSN element, as a network of old has it, and SAE in an element beside
    /// it: the compatibility mode (2.4), for stations that stumble over more than they know. One that does
    /// not read the other element joins by the pre-shared key.
    With,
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
/// the oldest first. PSK by SHA-256 is there as the document asks (2.3). The vendor's has it not (ESP-IDF
/// `b30ad8bac20b2d768f14438f5ccce8fe98412223` `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`,
/// `hostap_init`).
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

/// RSN element of an access point that overrides it: CCMP group and pairwise ciphers, PSK, and no
/// capabilities, so a client by the pre-shared key has no protected management frames there (2.4, 4. a): MFPC is
/// for a network that has what needs it, and ours has nothing that does.
pub const AP_OVERRIDDEN_RSN_ELEMENT: [u8; RSN_SINGLE_SUITE_ELEMENT_LEN] = rsn_single_suite_element(
    CipherSuite::CCMP_128,
    CipherSuite::CCMP_128,
    AkmSuite::PSK,
    RsnCapabilities::NONE,
);

/// The elements that override it: an RSNE Override of what the RSN element of WPA3 alone says, and an RSNXE
/// Override that announces hash to element. There is no RSNXE.
pub const AP_OVERRIDING_ELEMENTS: [u8; OVERRIDING_CAPACITY] = overriding_elements(
    AP_WPA3_RSN_ELEMENT,
    RsnExtendedCapabilities::from_bytes([0; 2]).with_sae_h2e(true),
);

const OVERRIDDEN_ELEMENTS: BssSecurityElements =
    match BssSecurityElements::new(&AP_OVERRIDDEN_RSN_ELEMENT, &[]) {
        Some(elements) => match elements.overridden(&AP_OVERRIDING_ELEMENTS) {
            Some(elements) => elements,
            None => panic!("the overriding elements are within a beacon's room for them"),
        },
        None => panic!("the RSN element is within a beacon's room for it"),
    };

/// The octets of a policy's elements in the Message 3 that has all of them, at the most.
pub(crate) const LONGEST_ELEMENTS: usize = {
    const fn longer(one: usize, other: BssSecurityElements) -> usize {
        let other = other.rsne().len() + other.rsnxe().len() + other.overriding().len();
        if one > other { one } else { other }
    }
    longer(
        longer(
            longer(longer(0, WPA2_ELEMENTS), WPA3_ELEMENTS),
            WPA2_AND_WPA3_ELEMENTS,
        ),
        OVERRIDDEN_ELEMENTS,
    )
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
            Self::Wpa2 | Self::Wpa2AndWpa3(_) | Self::Wpa3 => LinkProtection::Ccmp,
        }
    }

    /// The security elements the beacon, the probe response and EAPOL
    /// Message 3 carry; both are empty for an Open BSS.
    pub const fn advertisement(self) -> BssSecurityElements {
        match self {
            Self::Open => BssSecurityElements::OPEN,
            Self::Wpa2 => WPA2_ELEMENTS,
            Self::Wpa2AndWpa3(RsnOverriding::Without) => WPA2_AND_WPA3_ELEMENTS,
            Self::Wpa2AndWpa3(RsnOverriding::With) => OVERRIDDEN_ELEMENTS,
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
    /// Which element of ours it names.
    selection: Option<RsnVariant>,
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
        let selection = match request.rsn_selection {
            ElementOccurrence::Absent => None,
            ElementOccurrence::Once(selection) => {
                Some(RsnVariant::selected(selection).ok_or(NotOffered)?)
            }
            ElementOccurrence::Repeated => return Err(NotOffered),
        };
        Ok(Self {
            rsn,
            rsn_ie,
            rsnxe,
            selection,
        })
    }

    /// The request's exact elements, which Message 2 repeats.
    fn elements(&self) -> Result<OwnedAssociationSecurityIes, NotOffered> {
        let own = OwnedAssociationSecurityIes::try_copy(self.rsn_ie, self.rsnxe);
        match self.selection {
            None => own,
            Some(variant) => own.and_then(|own| own.selecting(variant)),
        }
        .map_err(|_| NotOffered)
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
    /// It is able of hash to element, and heard that the network is.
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
    overriding: RsnOverriding,
) -> Result<PersonalRequest<'a>, NotOffered> {
    let request = RsnRequest::of(request)?;
    if let RsnOverriding::With = overriding {
        return admit_overridden(request);
    }
    Ok(match request.rsn.sole_akm().ok_or(NotOffered)? {
        Akm::Psk => PersonalRequest::Psk(PskRequest::of(&request, RsnApSuite::Psk)?),
        Akm::PskSha256 => PersonalRequest::Psk(PskRequest::of(&request, RsnApSuite::PskSha256)?),
        Akm::Sae => PersonalRequest::Sae(SaeRequest::of(request)?),
    })
}

/// The same where SAE stands in the element that overrides: the request asks for what the element that it
/// names says (15.3).
///
/// One that names none does not read them, and joins by either. It may know from elsewhere that the network has
/// SAE, and it has not heard that it has hash to element, so nobody hid that from it. SOURCE: ESP-IDF
/// `b30ad8bac20b2d768f14438f5ccce8fe98412223`
/// `components/wpa_supplicant/esp_supplicant/src/esp_hostap.c`, `hostap_new_assoc_sta`
/// (`rsn_override_omit_rsnxe`).
fn admit_overridden(request: RsnRequest<'_>) -> Result<PersonalRequest<'_>, NotOffered> {
    match (request.rsn.sole_akm().ok_or(NotOffered)?, request.selection) {
        (Akm::Psk, None | Some(RsnVariant::Rsne)) => {
            // The element that it is of says no MFPC, so the association protects none (IEEE Std
            // 802.11-2024, 12.6.3).
            if request.rsn.management_frame_protection().required() {
                return Err(NotOffered);
            }
            Ok(PersonalRequest::Psk(PskRequest {
                management: FrameProtection::Unprotected,
                ..PskRequest::of(&request, RsnApSuite::Psk)?
            }))
        }
        (Akm::Sae, Some(RsnVariant::RsneOverride)) => {
            Ok(PersonalRequest::Sae(SaeRequest::of(request)?))
        }
        (Akm::Sae, None) => Ok(PersonalRequest::Sae(SaeRequest {
            sae_h2e: false,
            ..SaeRequest::of(request)?
        })),
        (Akm::Psk | Akm::PskSha256 | Akm::Sae, _) => Err(NotOffered),
    }
}

#[cfg(test)]
mod tests;
