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

/// What one station request admits.
///
/// A personal request never downgrades: WPA2-Personal admits PSK or, as the
/// vendor's WPA3-enabled station does, upgrades to SAE whenever the access
/// point offers it; WPA3-Personal admits SAE only.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaSecurityPolicy {
    Open,
    Wpa2Personal,
    /// PSK credentials only: never select SAE, including transition BSSes.
    Wpa2Psk,
    Wpa3Personal,
}

impl StaSecurityPolicy {
    /// The data protection of the link.
    pub const fn link_protection(self) -> LinkProtection {
        match self {
            Self::Open => LinkProtection::Open,
            Self::Wpa2Personal | Self::Wpa2Psk | Self::Wpa3Personal => LinkProtection::Ccmp,
        }
    }

    /// The station's management frame protection. A personal station is
    /// always capable, as the vendor supplicant's configuration sets MFPC,
    /// and WPA3-Personal requires it.
    pub const fn management_protection(self) -> ManagementProtection {
        match self {
            Self::Open => ManagementProtection::Disabled,
            Self::Wpa2Personal | Self::Wpa2Psk => ManagementProtection::Capable,
            Self::Wpa3Personal => ManagementProtection::Required,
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
/// PSK-SHA256 over PSK; [`StaSecurityPolicy::Wpa3Personal`] admits SAE only.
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
    // Ours shows it in both places, so the two show it in the same one wherever the access point does.
    let shows_spp =
        capabilities.spp_capable() || extended.is_some_and(|extended| extended.spp_capable());
    let spp = if shows_spp {
        Spp::Negotiated
    } else {
        Spp::NotNegotiated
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
    let akm = match policy {
        _ if sae && policy != StaSecurityPolicy::Wpa2Psk => {
            AssociationAkm::Sae(if extended.is_some_and(|extended| extended.sae_h2e()) {
                SaePwe::HashToElement
            } else {
                SaePwe::HuntingAndPecking
            })
        }
        StaSecurityPolicy::Wpa3Personal | StaSecurityPolicy::Open => {
            return Err(StaSecurityError::UnsupportedAkm);
        }
        StaSecurityPolicy::Wpa2Personal | StaSecurityPolicy::Wpa2Psk
            if rsn.akm_suites().contains(AkmSuite::PSK_SHA256) =>
        {
            AssociationAkm::PskSha256
        }
        StaSecurityPolicy::Wpa2Personal | StaSecurityPolicy::Wpa2Psk
            if rsn.akm_suites().contains(AkmSuite::PSK) =>
        {
            AssociationAkm::Psk
        }
        StaSecurityPolicy::Wpa2Personal | StaSecurityPolicy::Wpa2Psk => {
            return Err(StaSecurityError::UnsupportedAkm);
        }
    };
    // Advertise support and retain the negotiated decision for key installation.
    // SOURCE[HIL_VENDOR_HE20_NDPA_CBF_2026_07_24]: frame 7624 carries RSN
    // Capabilities 0x0400 in the successful HE association request.
    Ok(personal_rsn(
        akm,
        spp,
        management,
        if rsn.group_management_cipher().is_some() {
            GroupManagementSuite::Named
        } else {
            GroupManagementSuite::Omitted
        },
    ))
}

/// The RSN element and the RSNXE of a personal association negotiating `akm`. `suite` says whether
/// the RSN element names the group management cipher.
///
/// SPP A-MSDUs are shown in both, under each AKM. The RSNXE is their place by IEEE Std 802.11-2024
/// (9.4.2.240, 10.11), and the RSN Capabilities by the edition of 2020: an access point that knows
/// one of them alone finds it.
///
/// DEPARTURE: the edition of 2024 reserves the bit of the RSN Capabilities (9.4.2.23), and a reserved
/// bit is sent as zero. Ours is set: an access point of the edition before has no other to go by. The
/// owner's word, 2026-12-24.
pub fn personal_rsn(
    akm: AssociationAkm,
    spp: Spp,
    management: ManagementProtection,
    suite: GroupManagementSuite,
) -> SelectedRsn {
    use oer_protocols_ieee80211_wire::security::rsn::RsnExtendedCapabilities;
    use oer_protocols_ieee80211_wire::security::{GroupManagementCipher, RsnAssociation};
    let sae = matches!(akm, AssociationAkm::Sae(_));
    let capabilities = RsnCapabilities::NONE
        .with_spp_capable(true)
        .with_mfpc(management.capable())
        .with_mfpr(management.required());
    SelectedRsn::rsn(
        RsnAssociation {
            akm,
            spp,
            management: management
                .capable()
                .then_some(GroupManagementCipher::BipCmac128),
            pmkid: None,
        },
        capabilities,
        Some(
            RsnExtendedCapabilities::from_bytes([0; 2])
                .with_sae_h2e(sae)
                .with_spp_capable(true),
        ),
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
        StaSecurityPolicy::Wpa2Personal
        | StaSecurityPolicy::Wpa2Psk
        | StaSecurityPolicy::Wpa3Personal => select_personal_rsn(access_point, policy),
    }
}

#[cfg(test)]
mod tests;
