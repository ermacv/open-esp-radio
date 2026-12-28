//! Association RSN element validation and suite selection.
//!
//! An authenticator validates a station's Association element with it. Peer queues, callbacks and
//! chip node pointers are deliberately outside this crate.
//!
//! Received bytes reach this module; nothing here panics on them.

use oer_protocols_ieee80211_wire::security::rsn::{
    CipherSuite, RsnCapabilities, RsnElement, RsnSyntaxError,
};
use oer_protocols_ieee80211_wire::security::{ManagementProtection, Pmkid};

use crate::Akm;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RsnElementError {
    Malformed,
    UnsupportedVersion,
    UnsupportedGroupCipher,
    UnsupportedPairwiseCipher,
    UnsupportedAkm,
    UnsupportedGroupManagementCipher,
}

/// An element that passed [`validate_rsn_element`], over the octets it lies in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ValidatedRsnElement<'a> {
    element: RsnElement<'a>,
    akm: Akm,
    capabilities: RsnCapabilities,
}

impl<'a> ValidatedRsnElement<'a> {
    /// The first supported suite of the element's AKM list.
    pub const fn akm(&self) -> Akm {
        self.akm
    }

    pub const fn capabilities(&self) -> RsnCapabilities {
        self.capabilities
    }

    /// Whether the element's AKM list names `akm`.
    pub fn lists_akm(&self, akm: Akm) -> bool {
        self.element
            .akm_suites()
            .iter()
            .any(|selector| Akm::from_suite_selector(selector) == Some(akm))
    }

    /// The AKM of an element that names one alone, as an association's does (IEEE Std 802.11-2024, 12.6.3).
    pub fn sole_akm(&self) -> Option<Akm> {
        let mut suites = self.element.akm_suites().iter();
        match (suites.next(), suites.next()) {
            (Some(suite), None) => Akm::from_suite_selector(suite),
            (None, _) | (_, Some(_)) => None,
        }
    }

    /// The PMKIDs the element lists, in order: a station resuming a cached PMKSA names its PMKID.
    pub fn pmkids(&self) -> impl Iterator<Item = Pmkid> + use<'a> {
        self.element.pmkids()
    }

    /// The management frame protection the element advertises: its MFPC
    /// and MFPR. Validation refused MFPR without MFPC.
    pub const fn management_frame_protection(&self) -> ManagementProtection {
        if self.capabilities.mfpr() {
            ManagementProtection::Required
        } else if self.capabilities.mfpc() {
            ManagementProtection::Capable
        } else {
            ManagementProtection::Disabled
        }
    }
}

/// Validate the CCMP subset implemented by the handshake state machines and
/// select the first supported [`Akm`] of the element.
///
/// A syntactically incomplete element is [`RsnElementError::Malformed`]
/// before any suite or capability policy is applied. A listed PMKID is
/// reported, not judged: whether a PMKSA can be resumed is the caller's.
pub fn validate_rsn_element(bytes: &[u8]) -> Result<ValidatedRsnElement<'_>, RsnElementError> {
    let rsn = RsnElement::parse(bytes).map_err(|error| match error {
        RsnSyntaxError::Malformed => RsnElementError::Malformed,
        RsnSyntaxError::UnsupportedVersion => RsnElementError::UnsupportedVersion,
    })?;

    if rsn.group_data_cipher() != CipherSuite::CCMP_128 {
        return Err(RsnElementError::UnsupportedGroupCipher);
    }
    if !rsn.pairwise_ciphers().contains(CipherSuite::CCMP_128) {
        return Err(RsnElementError::UnsupportedPairwiseCipher);
    }
    let capabilities = rsn.capabilities().unwrap_or(RsnCapabilities::NONE);
    let capable = capabilities.mfpc();
    // SAE requires management frame protection.
    let akm = rsn
        .akm_suites()
        .iter()
        .filter_map(Akm::from_suite_selector)
        .find(|akm| capable || *akm != Akm::Sae)
        .ok_or(RsnElementError::UnsupportedAkm)?;
    // Required protection without the capability is contradictory, and so
    // is a group management cipher of a party that protects nothing.
    if capabilities.mfpr() && !capable {
        return Err(RsnElementError::Malformed);
    }
    match rsn.group_management_cipher() {
        None => {}
        Some(_) if !capable => return Err(RsnElementError::Malformed),
        Some(cipher) if cipher == CipherSuite::BIP_CMAC_128 => {}
        Some(_) => return Err(RsnElementError::UnsupportedGroupManagementCipher),
    }
    Ok(ValidatedRsnElement {
        element: rsn,
        akm,
        capabilities,
    })
}

#[cfg(test)]
mod tests;
