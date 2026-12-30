//! The RSN element and RSNXE of a station's association request.

use super::{PMKID_LIST_LEN, SELECTED_RSN_IE_LEN, SELECTED_SECURITY_IES_CAPACITY};

use crate::security::{
    AssociationAkm, AssociationSecurity, GroupManagementCipher, Pmkid, RsnAssociation,
};

use crate::security::rsn::{
    CipherSuite, RSN_GROUP_MANAGEMENT_ELEMENT_LEN, RsnCapabilities, RsnExtendedCapabilities,
    rsn_group_management_element, rsn_single_suite_element, rsnx_element,
};

/// Whether an RSN element names the group management cipher of an association that has one. An
/// element without the suite says the default, BIP-CMAC-128 (IEEE Std 802.11-2024, 9.4.2.23.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupManagementSuite {
    Named,
    Omitted,
}

/// The association request's RSN element and RSNXE, and the security they
/// negotiate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SelectedRsn {
    length: oer_portable_values_bounded::Length<SELECTED_SECURITY_IES_CAPACITY>,
    bytes: [u8; SELECTED_SECURITY_IES_CAPACITY],
    security: AssociationSecurity,
}

impl SelectedRsn {
    /// An Open association: no security element.
    pub const OPEN: Self = Self {
        length: oer_portable_values_bounded::Length::ZERO,
        bytes: [0; SELECTED_SECURITY_IES_CAPACITY],
        security: AssociationSecurity::Open,
    };

    /// The security elements of the association request.
    pub fn as_bytes(&self) -> &[u8] {
        self.length.prefix(&self.bytes)
    }

    /// The security the association negotiates.
    pub const fn security(&self) -> AssociationSecurity {
        self.security
    }

    /// The same selection naming `pmkid`: an SAE association that resumes a
    /// cached PMKSA lists its PMKID after the RSN capabilities, as the
    /// vendor's `wpa_gen_wpa_ie_rsn` does for the current PMKSA. `None` for
    /// a selection that is not SAE or already names a PMKID: only SAE associations are cached.
    pub fn with_pmkid(self, pmkid: Pmkid) -> Option<Self> {
        let AssociationSecurity::Rsn(mut association) = self.security else {
            return None;
        };
        if !matches!(association.akm, AssociationAkm::Sae(_)) {
            return None;
        }
        if association.pmkid.is_some() {
            return None;
        }
        association.pmkid = Some(pmkid);
        let mut resumed = self;
        resumed.security = AssociationSecurity::Rsn(association);
        let mut reader = oer_portable_values_wire::Reader::new(self.as_bytes());
        reader.array::<SELECTED_RSN_IE_LEN>().ok()?;
        // An element that goes on behind the capabilities has an empty list before the suite: the
        // PMKID's takes its place.
        let element = resumed.bytes.first_chunk_mut::<2>()?;
        let header = crate::management::ElementHeader::from_bytes(*element);
        let goes_on = usize::from(header.length()) > SELECTED_RSN_IE_LEN.saturating_sub(2);
        let grows = if goes_on {
            reader.array::<2>().ok()?;
            const { crate::encoding::octet::<{ PMKID_LIST_LEN - 2 }>() }
        } else {
            const { crate::encoding::octet::<PMKID_LIST_LEN>() }
        };
        // The suite, if there is one, and the RSNXE.
        let rest = reader.remaining();
        *element = header
            .with_length(header.length().checked_add(grows)?)
            .to_bytes();
        crate::encoding::write_array::<SELECTED_RSN_IE_LEN, _, _>(
            &mut resumed.bytes,
            &crate::management::PmkidCount::from_bytes([0; 2])
                .with_count(1)
                .to_bytes(),
        );
        crate::encoding::write_array::<{ SELECTED_RSN_IE_LEN + 2 }, _, _>(
            &mut resumed.bytes,
            pmkid.octets(),
        );
        let behind = SELECTED_RSN_IE_LEN + PMKID_LIST_LEN;
        oer_portable_values_wire::Writer::new(resumed.bytes.get_mut(behind..)?)
            .write(rest)
            .ok()?;
        resumed.length =
            oer_portable_values_bounded::Length::new(behind.checked_add(rest.len())?).ok()?;
        Some(resumed)
    }

    /// The same selection as it was before [`Self::with_pmkid`], for an access point that does not go on by the key that
    /// was named; `None` of one that names none.
    pub fn without_pmkid(self) -> Option<Self> {
        let AssociationSecurity::Rsn(association @ RsnAssociation { pmkid: Some(_), .. }) =
            self.security
        else {
            return None;
        };
        let mut plain = self;
        plain.security = AssociationSecurity::Rsn(RsnAssociation {
            pmkid: None,
            ..association
        });
        let mut reader = oer_portable_values_wire::Reader::new(self.as_bytes());
        reader
            .array::<{ SELECTED_RSN_IE_LEN + PMKID_LIST_LEN }>()
            .ok()?;
        // The suite, if there is one, and the RSNXE.
        let rest = reader.remaining();
        let element = plain.bytes.first_chunk_mut::<2>()?;
        let header = crate::management::ElementHeader::from_bytes(*element);
        // A suite stands behind a list, and an empty one takes the PMKID's place.
        let goes_on =
            usize::from(header.length()) > const { SELECTED_RSN_IE_LEN + PMKID_LIST_LEN - 2 };
        let shrinks = if goes_on {
            const { crate::encoding::octet::<{ PMKID_LIST_LEN - 2 }>() }
        } else {
            const { crate::encoding::octet::<PMKID_LIST_LEN>() }
        };
        *element = header
            .with_length(header.length().checked_sub(shrinks)?)
            .to_bytes();
        crate::encoding::write_array::<SELECTED_RSN_IE_LEN, _, _>(&mut plain.bytes, &[0; 2]);
        let behind = if goes_on {
            const { SELECTED_RSN_IE_LEN + 2 }
        } else {
            SELECTED_RSN_IE_LEN
        };
        let end = behind.checked_add(rest.len())?;
        oer_portable_values_wire::Writer::new(plain.bytes.get_mut(behind..)?)
            .write(rest)
            .ok()?;
        plain.length = oer_portable_values_bounded::Length::new(end).ok()?;
        // As it was made: no octet of the key's name stays behind its end.
        plain.bytes.get_mut(end..)?.fill(0);
        Some(plain)
    }
}

impl SelectedRsn {
    /// The RSN element of `association` with `capabilities`, and the RSNXE
    /// of `extended` when there is one; the caller chose every field.
    ///
    /// The element names CCMP, the one cipher this codec encodes, as group
    /// data and pairwise cipher, the association's single AKM and, as `suite` says, its group
    /// management cipher. A PMKID follows through
    /// [`Self::with_pmkid`]; `association.pmkid` is recorded as `None`.
    pub fn rsn(
        association: RsnAssociation,
        capabilities: RsnCapabilities,
        extended: Option<RsnExtendedCapabilities>,
        suite: GroupManagementSuite,
    ) -> Self {
        let mut selected = Self::OPEN;
        selected.security = AssociationSecurity::Rsn(RsnAssociation {
            pmkid: None,
            ..association
        });
        let akm = association.akm.akm().suite_selector();
        match (suite, association.management) {
            (GroupManagementSuite::Named, Some(GroupManagementCipher::BipCmac128)) => {
                let element = rsn_group_management_element(
                    CipherSuite::CCMP_128,
                    CipherSuite::CCMP_128,
                    akm,
                    capabilities,
                    CipherSuite::BIP_CMAC_128,
                );
                selected.write::<RSN_GROUP_MANAGEMENT_ELEMENT_LEN>(&element, extended)
            }
            (GroupManagementSuite::Named, None) | (GroupManagementSuite::Omitted, _) => {
                let element = rsn_single_suite_element(
                    CipherSuite::CCMP_128,
                    CipherSuite::CCMP_128,
                    akm,
                    capabilities,
                );
                selected.write::<SELECTED_RSN_IE_LEN>(&element, extended)
            }
        }
        selected
    }

    /// Write `element` and, behind it, the RSNXE of `extended`.
    fn write<const LEN: usize>(
        &mut self,
        element: &[u8; LEN],
        extended: Option<RsnExtendedCapabilities>,
    ) {
        crate::encoding::write_array::<0, _, _>(&mut self.bytes, element);
        self.length = oer_portable_values_bounded::Length::constant::<LEN>();
        if let Some(extended) = extended {
            let extended = rsnx_element(extended);
            let extended = extended.as_bytes();
            for (octet, value) in self.bytes.iter_mut().skip(LEN).zip(extended) {
                *octet = *value;
            }
            self.length =
                oer_portable_values_bounded::Length::clamped(LEN.saturating_add(extended.len()));
        }
    }
}
