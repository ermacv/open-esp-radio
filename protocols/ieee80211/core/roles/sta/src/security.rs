//! The station's security policy: which advertised BSS security one request
//! admits and the RSN selection its association request carries.

use oer_protocols_ieee80211_wire::{
    scan::ScanRecord,
    security::{
        AssociationAkm, LinkProtection, ManagementProtection, SaePwe, Spp,
        rsn::{
            AkmSuite, CipherSuite, RsnCapabilities, RsnElement, RsnSyntaxError, rsnx_capabilities,
        },
    },
    station::{GroupManagementSuite, SelectedRsn},
};

/// What one station request admits, by the modes of the Wi-Fi Alliance's WPA3 Specification 4.0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaSecurityPolicy {
    Open,
    /// The pre-shared key alone: SAE is never taken, where a network has both too.
    Wpa2,
    /// The transition mode (2.3): SAE wherever the access point offers it with protected management
    /// frames, as the vendor's WPA3-enabled station does, else the pre-shared key.
    Wpa2AndWpa3(SaeMethods),
    /// SAE alone (2.2).
    Wpa3(SaeMethods),
}

/// By which methods the password element of the profile's password is made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaeMethods {
    Either,
    /// By hash to element alone: the password has an identifier (IEEE Std 802.11-2024, 12.4.4.2.3).
    HashToElement,
}

impl StaSecurityPolicy {
    /// The data protection of the link.
    pub const fn link_protection(self) -> LinkProtection {
        match self {
            Self::Open => LinkProtection::Open,
            Self::Wpa2 | Self::Wpa2AndWpa3(_) | Self::Wpa3(_) => LinkProtection::Ccmp,
        }
    }

    /// The station's management frame protection. A personal station is
    /// always capable, as the vendor supplicant's configuration sets MFPC,
    /// and one that takes SAE alone requires it.
    pub const fn management_protection(self) -> ManagementProtection {
        match self {
            Self::Open => ManagementProtection::Disabled,
            Self::Wpa2 | Self::Wpa2AndWpa3(_) => ManagementProtection::Capable,
            Self::Wpa3(_) => ManagementProtection::Required,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaSecurityError {
    SecurityModeMismatch,
    MissingRsn,
    MalformedRsn,
    UnsupportedVersion,
    UnsupportedGroupCipher,
    UnsupportedPairwiseCipher,
    UnsupportedAkm,
    /// The access point has SAE by hunting and pecking alone, and the password has an identifier.
    NoHashToElement,
    /// The access point protects management frames with a group management
    /// cipher other than BIP-CMAC-128.
    UnsupportedGroupManagementCipher,
}

/// Whether `record` matches one exact requested security mode.
///
/// Mixed WPA/WPA2 advertisements are intentionally rejected. Open means
/// that the Privacy capability is clear and neither RSN nor legacy WPA
/// was observed; WPA2 means a Privacy-marked, RSN-only BSS. Full WPA2
/// suite validation remains at association encoding.
pub fn matches_security(record: &ScanRecord, mode: LinkProtection) -> bool {
    match mode {
        LinkProtection::Open => {
            record.information_elements == oer_protocols_ieee80211_wire::scan::ElementList::Complete
                && !record.privacy()
                && !record.rsn()
                && record.legacy_wpa == oer_protocols_ieee80211_wire::scan::ElementPresence::Absent
        }
        LinkProtection::Ccmp => {
            record.information_elements == oer_protocols_ieee80211_wire::scan::ElementList::Complete
                && record.privacy()
                && record.rsn_ie_count == 1
                && record.legacy_wpa == oer_protocols_ieee80211_wire::scan::ElementPresence::Absent
        }
    }
}

/// Select the RSN element (and RSNXE) of a personal association.
///
/// As the vendor's `ieee80211_parse_rsn` does, the station uses SAE whenever
/// the access point offers it with management frame protection, then prefers
/// PSK-SHA256 over PSK; [`StaSecurityPolicy::Wpa3`] admits SAE only. SAE by hunting and pecking is not there for a password
/// with an identifier.
/// The station protects management frames whenever the access point is
/// capable of it: the vendor supplicant then sets MFPC in its own element
/// (the configuration's `capable` is always set). MFPR is the policy's: a station that takes SAE
/// alone sets it, one that takes PSK too does not, whatever AKM is chosen (Wi-Fi Alliance WPA3
/// Specification 4.0, 2.2 and 2.3). The vendor's sets it wherever SAE is chosen. The bit says what
/// the station admits: a link between two that are capable is protected either way.
/// Under SAE it adds an RSNXE announcing hash to element, as the vendor's
/// default `sae_pwe_h2e` (both methods) makes `wpa_gen_rsnxe` do. Only the
/// default group management cipher, BIP-CMAC-128, is implemented. The element names it when the
/// access point's does (IEEE Std 802.11-2024, 12.6.3); the vendor supplicant leaves the default
/// out always.
///
/// SOURCE(esp32s31): complete pinned `libnet80211.a[ieee80211_input.o]::
/// ieee80211_parse_rsn` (AKM switch table `CSWTCH.75`, PMF flag
/// `g_ic+0x210`); ESP-IDF `wpa_gen_wpa_ie_rsn` and `wpa_gen_rsnxe`.
fn select_personal_rsn(
    access_point: &ScanRecord,
    policy: StaSecurityPolicy,
) -> Result<SelectedRsn, StaSecurityError> {
    if !matches_security(access_point, LinkProtection::Ccmp) {
        return Err(StaSecurityError::SecurityModeMismatch);
    }
    let rsn = access_point.rsn_ie_bytes();
    if rsn.is_empty() {
        return Err(StaSecurityError::MissingRsn);
    }
    let rsn = RsnElement::parse(rsn).map_err(|error| match error {
        RsnSyntaxError::Malformed => StaSecurityError::MalformedRsn,
        RsnSyntaxError::UnsupportedVersion => StaSecurityError::UnsupportedVersion,
    })?;

    if rsn.group_data_cipher() != CipherSuite::CCMP_128 {
        return Err(StaSecurityError::UnsupportedGroupCipher);
    }
    if !rsn.pairwise_ciphers().contains(CipherSuite::CCMP_128) {
        return Err(StaSecurityError::UnsupportedPairwiseCipher);
    }
    // An advertised PMKID list is ignored.
    let capabilities = rsn.capabilities().unwrap_or(RsnCapabilities::NONE);
    let extended = rsnx_capabilities(access_point.rsnxe_bytes());
    let offer = if extended.is_some_and(|extended| extended.spp_capable()) {
        SppOffer::Rsnxe
    } else if capabilities.spp_capable() {
        SppOffer::RsnCapabilities
    } else {
        SppOffer::Nowhere
    };
    // DEPARTURE: IEEE Std 802.11-2024, 9.4.2.240, Table 9-373: a STA that supports the protected exchange of the
    // SSID "sets this field to 1" in every RSNXE. Ours says it to an access point that said it, and to no other: one
    // that reads a single octet of the element, or takes more for an error, would refuse the association. A bit that
    // somebody took out of the beacon is found in Message 3, which repeats the access point's RSNXE under its MIC. The
    // owner's word, 2026-12-29.
    let name = if extended.is_some_and(|extended| extended.ssid_protection()) {
        NameProtection::Offered
    } else {
        NameProtection::Nowhere
    };
    let management = if capabilities.mfpc() {
        policy.management_protection()
    } else {
        ManagementProtection::Disabled
    };
    if !management.capable() && (rsn.group_management_cipher().is_some() || capabilities.mfpr()) {
        return Err(StaSecurityError::MalformedRsn);
    }
    if management.capable()
        && rsn
            .group_management_cipher()
            .is_some_and(|cipher| cipher != CipherSuite::BIP_CMAC_128)
    {
        return Err(StaSecurityError::UnsupportedGroupManagementCipher);
    }
    let sae = management.capable() && rsn.akm_suites().contains(AkmSuite::SAE);
    let offered = if extended.is_some_and(|extended| extended.sae_h2e()) {
        SaePwe::HashToElement
    } else {
        SaePwe::HuntingAndPecking
    };
    // Why there is no SAE with this access point, where there is none.
    let by_sae = match policy {
        StaSecurityPolicy::Wpa3(methods) | StaSecurityPolicy::Wpa2AndWpa3(methods) if sae => {
            match (methods, offered) {
                (SaeMethods::HashToElement, SaePwe::HuntingAndPecking) => {
                    Err(StaSecurityError::NoHashToElement)
                }
                (SaeMethods::Either, _) | (SaeMethods::HashToElement, SaePwe::HashToElement) => {
                    Ok(AssociationAkm::Sae(offered))
                }
            }
        }
        StaSecurityPolicy::Wpa3(_)
        | StaSecurityPolicy::Wpa2AndWpa3(_)
        | StaSecurityPolicy::Wpa2
        | StaSecurityPolicy::Open => Err(StaSecurityError::UnsupportedAkm),
    };
    let akm = match (by_sae, policy) {
        (Ok(akm), _) => akm,
        (Err(why), StaSecurityPolicy::Wpa3(_) | StaSecurityPolicy::Open) => return Err(why),
        (Err(why), StaSecurityPolicy::Wpa2AndWpa3(_) | StaSecurityPolicy::Wpa2) => {
            if rsn.akm_suites().contains(AkmSuite::PSK_SHA256) {
                AssociationAkm::PskSha256
            } else if rsn.akm_suites().contains(AkmSuite::PSK) {
                AssociationAkm::Psk
            } else {
                return Err(why);
            }
        }
    };
    // Advertise support and retain the negotiated decision for key installation.
    // SOURCE[HIL_VENDOR_HE20_NDPA_CBF_2026_07_24]: frame 7624 carries RSN
    // Capabilities 0x0400 in the successful HE association request.
    Ok(personal_rsn(
        akm,
        (offer, name),
        management,
        if rsn.group_management_cipher().is_some() {
            GroupManagementSuite::Named
        } else {
            GroupManagementSuite::Omitted
        },
    ))
}

/// Where an access point shows that it is capable of SPP A-MSDUs. One that shows it in both places is
/// of the edition of 2024.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SppOffer {
    Nowhere,
    /// In its RSN Capabilities, as the edition of 2020 has it.
    RsnCapabilities,
    /// In its RSNXE (IEEE Std 802.11-2024, 9.4.2.240, 10.11).
    Rsnxe,
}

/// Whether an access point shows that its Message 3 has the network's name (IEEE Std 802.11-2024, 12.7.6.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameProtection {
    Nowhere,
    Offered,
}

/// The RSN element of a personal association negotiating `akm`, and its RSNXE where it says
/// something: hash to element under SAE, SPP A-MSDUs, and the name in Message 3. `suite` says whether the RSN element names
/// the group management cipher.
///
/// The station shows SPP A-MSDUs in its RSN Capabilities to everybody, and in its RSNXE to an access
/// point that does so itself. The two then agree on them wherever the access point shows them, by
/// the same place. The name in Message 3 is asked of one that offers it. No other access point sees an
/// RSNXE under a PSK, which it may not know.
///
/// DEPARTURE: the edition of 2024 reserves the bit of the RSN Capabilities (9.4.2.23), and a reserved
/// bit is sent as zero. Ours is set: an access point of the edition before has no other to go by. The
/// owner's word, 2026-12-24.
pub fn personal_rsn(
    akm: AssociationAkm,
    (offer, name): (SppOffer, NameProtection),
    management: ManagementProtection,
    suite: GroupManagementSuite,
) -> SelectedRsn {
    use oer_protocols_ieee80211_wire::security::rsn::RsnExtendedCapabilities;
    use oer_protocols_ieee80211_wire::security::{GroupManagementCipher, RsnAssociation};
    let sae = matches!(akm, AssociationAkm::Sae(_));
    let extended_spp = offer == SppOffer::Rsnxe;
    let capabilities = RsnCapabilities::NONE
        .with_spp_capable(true)
        .with_mfpc(management.capable())
        .with_mfpr(management.required());
    SelectedRsn::rsn(
        RsnAssociation {
            akm,
            spp: match offer {
                SppOffer::Nowhere => Spp::NotNegotiated,
                SppOffer::RsnCapabilities | SppOffer::Rsnxe => Spp::Negotiated,
            },
            management: management
                .capable()
                .then_some(GroupManagementCipher::BipCmac128),
            pmkid: None,
        },
        capabilities,
        (sae || extended_spp || name == NameProtection::Offered).then(|| {
            RsnExtendedCapabilities::NONE
                .with_sae_h2e(sae)
                .with_spp_capable(extended_spp)
                .with_ssid_protection(name == NameProtection::Offered)
        }),
        suite,
    )
}

/// Select the association security elements for one station request.
///
/// Open never accepts a Privacy/RSN/WPA advertisement. A personal request
/// never accepts an open or mixed WPA/WPA2 advertisement, and then validates
/// the complete retained RSN suites before returning source-owned elements.
pub fn select_association_rsn(
    access_point: &ScanRecord,
    policy: StaSecurityPolicy,
) -> Result<SelectedRsn, StaSecurityError> {
    match policy {
        StaSecurityPolicy::Open if matches_security(access_point, LinkProtection::Open) => {
            Ok(SelectedRsn::OPEN)
        }
        StaSecurityPolicy::Open => Err(StaSecurityError::SecurityModeMismatch),
        StaSecurityPolicy::Wpa2AndWpa3(_)
        | StaSecurityPolicy::Wpa2
        | StaSecurityPolicy::Wpa3(_) => select_personal_rsn(access_point, policy),
    }
}

#[cfg(test)]
mod tests;
