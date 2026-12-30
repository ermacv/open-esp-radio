use super::*;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::security::{
    Pmkid,
    rsn::{
        AkmSuite, CipherSuite, RSN_GROUP_MANAGEMENT_ELEMENT_LEN, RsnCapabilities,
        RsnExtendedCapabilities, rsn_group_management_element, rsnx_element,
    },
};

/// RSN Capabilities as the tests' elements are written: one little-endian
/// value.
const MFPR: u16 = 1 << 6;
const MFPC: u16 = 1 << 7;
/// Of a password without an identifier.
const EITHER: SaeMethods = SaeMethods::Either;
/// The station's RSNXE under SAE.
const SAE_RSNXE: [u8; 3] = [244, 1, 0x20];

const BSSID: [u8; 6] = [0x30, 0x05, 0x5c, 0x11, 0x22, 0x33];
const SELECTED_RSN_IE_LEN: usize = 22;
/// The RSN element, a PMKID list naming one PMKID and the RSNXE.
const SELECTED_SECURITY_IES_CAPACITY: usize = SELECTED_RSN_IE_LEN + 18 + 3;

/// SPP is agreed with an access point that shows it in its RSN Capabilities, as the edition of 2020
/// has it, in its RSNXE, as that of 2024 has, or in both. Ours shows it in the old
/// place always, and in its RSNXE to one that does so: under a PSK no other one sees an RSNXE.
#[test]
fn spp_is_agreed_wherever_the_access_point_shows_it() {
    use oer_protocols_ieee80211_wire::security::AssociationSecurity;
    // The reserved bit beside the old capability says nothing, with it and alone.
    const OLD: u16 = 1 << 10;
    const RESERVED: u16 = 1 << 11;
    let nothing: &[u8] = &[];
    let ours: &[u8] = &[244, 2, 0x01, 0x40];
    for (capabilities, rsnxe, expected, shows) in [
        (0, nothing, Spp::NotNegotiated, nothing),
        (0, &[244, 1, 0x20], Spp::NotNegotiated, nothing),
        (0, &[244, 2, 0x21, 0], Spp::NotNegotiated, nothing),
        (RESERVED, nothing, Spp::NotNegotiated, nothing),
        (OLD, nothing, Spp::Negotiated, nothing),
        (OLD | RESERVED, nothing, Spp::Negotiated, nothing),
        (OLD, &[244, 1, 0x20], Spp::Negotiated, nothing),
        (0, &[244, 2, 0x01, 0x40], Spp::Negotiated, ours),
        (OLD, &[244, 2, 0x21, 0x40], Spp::Negotiated, ours),
    ] {
        // Under SAE the RSNXE is there for hash to element, and has SPP by the same rule.
        for (akm, policy, h2e) in [
            (2, StaSecurityPolicy::Wpa2AndWpa3(EITHER), 0),
            (8, StaSecurityPolicy::Wpa3(EITHER), 0x20),
        ] {
            let protection = if akm == 8 { MFPC } else { 0 };
            let of = [0, 0x0f, 0xac, akm];
            let mut record = access_point_with_rsn(&[of], capabilities | protection);
            record.set_rsnxe(rsnxe).unwrap();
            let selected = select_association_rsn(&record, policy).unwrap();
            let AssociationSecurity::Rsn(association) = selected.security() else {
                panic!("personal association");
            };
            assert_eq!(association.spp, expected, "{capabilities:#x} {rsnxe:?}");
            assert_eq!(selected.as_bytes()[21], 4);
            let expected = match (h2e, shows) {
                (0, shows) => shows.to_vec(),
                (h2e, []) => std::vec![244, 1, h2e],
                (h2e, _) => std::vec![244, 2, 0x01 | h2e, 0x40],
            };
            assert_eq!(&selected.as_bytes()[22..], expected);
        }
    }
}

#[test]
fn a_wpa2_request_upgrades_to_sae_on_a_capable_transition_access_point() {
    let record = access_point_with_rsn(&[[0, 0x0f, 0xac, 8], [0, 0x0f, 0xac, 2]], 0x80);
    let selected = select_association_rsn(&record, StaSecurityPolicy::Wpa2AndWpa3(EITHER)).unwrap();
    assert_eq!(
        selected.negotiated_akm(),
        AssociationAkm::Sae(SaePwe::HuntingAndPecking)
    );
    assert_eq!(selected.as_bytes().len(), SELECTED_RSN_IE_LEN + 3);
    assert_eq!(&selected.as_bytes()[8..14], &[1, 0, 0, 0x0f, 0xac, 4]);
    assert_eq!(&selected.as_bytes()[14..20], &[1, 0, 0, 0x0f, 0xac, 8]);
    // SPP A-MSDU capable and MFPC alone: this station takes PSK too (WPA3 4.0, 2.3).
    assert_eq!(&selected.as_bytes()[20..22], &[0x80, 4]);
    // The RSNXE announces hash to element.
    assert_eq!(&selected.as_bytes()[22..], &SAE_RSNXE);
    assert!(selected.security().protects_management());
    let alone = select_association_rsn(&record, StaSecurityPolicy::Wpa3(EITHER)).unwrap();
    assert_eq!(
        alone.negotiated_akm(),
        AssociationAkm::Sae(SaePwe::HuntingAndPecking)
    );
    // One that takes SAE alone requires the protection, on the same BSS (2.2).
    assert_eq!(&alone.as_bytes()[20..22], &[0xc0, 4]);
}

#[test]
fn a_resumed_sae_association_lists_its_pmkid_before_the_rsnxe() {
    let record = access_point_with_rsn(&[[0, 0x0f, 0xac, 8]], 0xc0);
    let selected = select_association_rsn(&record, StaSecurityPolicy::Wpa3(EITHER)).unwrap();
    let resumed = selected.with_pmkid(Pmkid::from_octets([0x5a; 16])).unwrap();
    let bytes = resumed.as_bytes();
    assert_eq!(bytes.len(), SELECTED_SECURITY_IES_CAPACITY);
    assert_eq!(&bytes[..2], &[48, 38]);
    assert_eq!(&bytes[2..22], &selected.as_bytes()[2..22]);
    assert_eq!(&bytes[22..24], &[1, 0]);
    assert_eq!(&bytes[24..40], &[0x5a; 16]);
    assert_eq!(&bytes[40..], &SAE_RSNXE);
    assert_eq!(resumed.negotiated_akm(), selected.negotiated_akm());
    assert!(
        oer_protocols_ieee80211_wire::security::rsn::RsnElement::parse(&bytes[..40])
            .unwrap()
            .akm_suites()
            .contains(AkmSuite::SAE)
    );
}

#[test]
fn the_access_point_rsnxe_selects_hash_to_element() {
    let mut record = access_point_with_rsn(&[[0, 0x0f, 0xac, 8]], 0xc0);
    record.set_rsnxe(&[244, 1, 0x20]).unwrap();
    assert_eq!(
        select_association_rsn(&record, StaSecurityPolicy::Wpa3(EITHER))
            .unwrap()
            .negotiated_akm(),
        AssociationAkm::Sae(SaePwe::HashToElement)
    );
}

#[test]
fn sae_needs_management_frame_protection_and_wpa3_needs_sae() {
    // SAE without MFPC falls back to PSK for a WPA2 request only.
    let incapable = access_point_with_rsn(&[[0, 0x0f, 0xac, 8], [0, 0x0f, 0xac, 2]], 0);
    let selected =
        select_association_rsn(&incapable, StaSecurityPolicy::Wpa2AndWpa3(EITHER)).unwrap();
    assert_eq!(selected.negotiated_akm(), AssociationAkm::Psk);
    assert_eq!(selected.as_bytes().len(), SELECTED_RSN_IE_LEN);
    assert_eq!(
        select_association_rsn(&incapable, StaSecurityPolicy::Wpa3(EITHER)),
        Err(StaSecurityError::UnsupportedAkm)
    );
    let psk_only = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0x80);
    assert_eq!(
        select_association_rsn(&psk_only, StaSecurityPolicy::Wpa3(EITHER)),
        Err(StaSecurityError::UnsupportedAkm)
    );
}

#[test]
fn an_access_point_without_mfpc_keeps_management_frames_unprotected() {
    let selected = select_association_rsn(
        &access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0),
        StaSecurityPolicy::Wpa2AndWpa3(EITHER),
    )
    .unwrap();
    assert_eq!(&selected.as_bytes()[20..22], &[0, 4]);
    assert!(!selected.security().protects_management());
}

#[test]
fn psk_sha256_is_preferred_whenever_offered() {
    let record = access_point_with_rsn(&[[0, 0x0f, 0xac, 2], [0, 0x0f, 0xac, 6]], 0);
    assert_eq!(
        &select_association_rsn(&record, StaSecurityPolicy::Wpa2AndWpa3(EITHER))
            .unwrap()
            .as_bytes()[14..20],
        &[1, 0, 0, 0x0f, 0xac, 6]
    );
}

#[test]
fn required_management_frame_protection_needs_capability() {
    let required = access_point_with_rsn(&[[0, 0x0f, 0xac, 6]], MFPR | MFPC);
    let selected =
        select_association_rsn(&required, StaSecurityPolicy::Wpa2AndWpa3(EITHER)).unwrap();
    assert!(selected.security().protects_management());
    // The station stays capable only; it does not require protection.
    assert_eq!(&selected.as_bytes()[20..22], &[0x80, 4]);
    assert_eq!(
        select_association_rsn(
            &access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], MFPR),
            StaSecurityPolicy::Wpa2AndWpa3(EITHER)
        ),
        Err(StaSecurityError::MalformedRsn)
    );
}

#[test]
fn only_bip_cmac_128_protects_group_management_frames() {
    let mut gmac = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], MFPC);
    append_rsn_tail(&mut gmac, &[0, 0, 0x00, 0x0f, 0xac, 11]);
    assert_eq!(
        select_association_rsn(&gmac, StaSecurityPolicy::Wpa2AndWpa3(EITHER)),
        Err(StaSecurityError::UnsupportedGroupManagementCipher)
    );
}

#[test]
fn complete_optional_rsn_tails_are_consumed_exactly() {
    let mut with_pmkid = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0);
    let mut pmkid_tail = [0x5a; 18];
    pmkid_tail[..2].copy_from_slice(&1_u16.to_le_bytes());
    append_rsn_tail(&mut with_pmkid, &pmkid_tail);
    assert!(select_association_rsn(&with_pmkid, StaSecurityPolicy::Wpa2AndWpa3(EITHER)).is_ok());

    let mut with_group_management = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 1 << 7);
    append_rsn_tail(&mut with_group_management, &[0, 0, 0x00, 0x0f, 0xac, 6]);
    assert!(
        select_association_rsn(
            &with_group_management,
            StaSecurityPolicy::Wpa2AndWpa3(EITHER)
        )
        .is_ok()
    );
}

#[test]
fn truncated_or_trailing_rsn_optional_fields_are_rejected() {
    let mut truncated_pmkid = [0; 17];
    truncated_pmkid[..2].copy_from_slice(&1_u16.to_le_bytes());
    let truncated_group_management = [0, 0, 0x00, 0x0f, 0xac];
    let group_management_without_mfpc = [0, 0, 0x00, 0x0f, 0xac, 6];
    let trailing_after_group_management = [0, 0, 0x00, 0x0f, 0xac, 6, 0xa5];

    for tail in [
        &[0xa5][..],
        &truncated_pmkid,
        &truncated_group_management,
        &group_management_without_mfpc,
        &trailing_after_group_management,
    ] {
        let mut record = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0);
        append_rsn_tail(&mut record, tail);
        assert_eq!(
            select_association_rsn(&record, StaSecurityPolicy::Wpa2AndWpa3(EITHER)),
            Err(StaSecurityError::MalformedRsn)
        );
    }
}

#[test]
fn open_ap_needs_no_security_ie() {
    let mut record = ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        crate::scan::tests::INTERVAL,
    );
    record.set_supported_rates(&[0x82]).unwrap();
    assert!(
        select_association_rsn(&record, StaSecurityPolicy::Open)
            .unwrap()
            .as_bytes()
            .is_empty()
    );
    assert_eq!(
        select_association_rsn(&record, StaSecurityPolicy::Wpa2),
        Err(StaSecurityError::SecurityModeMismatch)
    );
}

#[test]
fn a_second_pmkid_is_rejected_without_growing_the_selected_elements() {
    let record = access_point_with_rsn(&[[0, 0x0f, 0xac, 8]], 0xc0);
    let selected = select_association_rsn(&record, StaSecurityPolicy::Wpa3(EITHER)).unwrap();
    let resumed = selected.with_pmkid(Pmkid::from_octets([0x5a; 16])).unwrap();
    assert_eq!(resumed.with_pmkid(Pmkid::from_octets([0xa5; 16])), None);
    assert_eq!(resumed.as_bytes().len(), SELECTED_SECURITY_IES_CAPACITY);
}

fn access_point_with_rsn(akms: &[[u8; 4]], capabilities: u16) -> ScanRecord {
    let mut record = ScanRecord::new(
        oer_protocols_ieee80211_wire::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        crate::scan::tests::INTERVAL,
    );
    record.set_ssid(b"test").unwrap();
    record.bssid = oer_protocols_ieee80211_wire::address::Bssid::new(
        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
    )
    .unwrap();
    record.ds_channel = Some(oer_protocols_ieee80211_wire::channel::Channel::ghz2_4(
        6,
        oer_protocols_ieee80211_wire::channel::ChannelWidth::Mhz20,
    ));
    record.capability_info = record.capability_info.with_privacy(true);
    record.rsn_ie_count = 1;
    record
        .set_supported_rates(&[0x82, 0x84, 0x8b, 0x96])
        .unwrap();
    let mut rsn_ie = [0; oer_protocols_ieee80211_wire::scan::RSN_IE_CAPACITY];
    let mut offset = 2;
    rsn_ie[offset..offset + 2].copy_from_slice(&1_u16.to_le_bytes());
    offset += 2;
    rsn_ie[offset..offset + 4].copy_from_slice(&[0, 0x0f, 0xac, 4]);
    offset += 4;
    rsn_ie[offset..offset + 2].copy_from_slice(&1_u16.to_le_bytes());
    offset += 2;
    rsn_ie[offset..offset + 4].copy_from_slice(&[0, 0x0f, 0xac, 4]);
    offset += 4;
    rsn_ie[offset..offset + 2].copy_from_slice(&(akms.len() as u16).to_le_bytes());
    offset += 2;
    for akm in akms {
        rsn_ie[offset..offset + 4].copy_from_slice(akm);
        offset += 4;
    }
    rsn_ie[offset..offset + 2].copy_from_slice(&capabilities.to_le_bytes());
    offset += 2;
    rsn_ie[0] = 48;
    rsn_ie[1] = (offset - 2) as u8;
    record.set_rsn_ie(&rsn_ie[..offset]).unwrap();
    record
}

fn append_rsn_tail(record: &mut ScanRecord, tail: &[u8]) {
    let mut rsn_ie = record.rsn_ie_bytes().to_vec();
    rsn_ie.extend_from_slice(tail);
    rsn_ie[1] = (rsn_ie.len() - 2) as u8;
    record.set_rsn_ie(&rsn_ie).unwrap();
}

/// The authentication a personal selection negotiated.
trait NegotiatedAkm {
    fn negotiated_akm(&self) -> oer_protocols_ieee80211_wire::security::AssociationAkm;
}

impl NegotiatedAkm for SelectedRsn {
    fn negotiated_akm(&self) -> oer_protocols_ieee80211_wire::security::AssociationAkm {
        match self.security() {
            oer_protocols_ieee80211_wire::security::AssociationSecurity::Rsn(association) => {
                association.akm
            }
            oer_protocols_ieee80211_wire::security::AssociationSecurity::Open => {
                panic!("an Open selection has no AKM")
            }
        }
    }
}

#[test]
fn a_wpa3_access_point_profile_selects_sae_with_hash_to_element() {
    // The elements a WPA3-Personal access point advertises: SAE with MFPC,
    // MFPR and BIP-CMAC-128, and an RSNXE announcing hash to element.
    let rsne: [u8; RSN_GROUP_MANAGEMENT_ELEMENT_LEN] = rsn_group_management_element(
        CipherSuite::CCMP_128,
        CipherSuite::CCMP_128,
        AkmSuite::SAE,
        RsnCapabilities::NONE.with_mfpc(true).with_mfpr(true),
        CipherSuite::BIP_CMAC_128,
    );
    let mut record = access_point_with_rsn(&[[0, 0x0f, 0xac, 8]], 0);
    record.set_rsn_ie(&rsne).unwrap();
    record
        .set_rsnxe(rsnx_element(RsnExtendedCapabilities::NONE.with_sae_h2e(true)).as_bytes())
        .unwrap();
    for policy in [
        StaSecurityPolicy::Wpa3(EITHER),
        StaSecurityPolicy::Wpa2AndWpa3(EITHER),
    ] {
        let selected = select_association_rsn(&record, policy).unwrap();
        assert_eq!(
            selected.negotiated_akm(),
            AssociationAkm::Sae(SaePwe::HashToElement)
        );
        assert!(selected.security().protects_management());
        // It names the cipher as the access point does.
        assert_eq!(selected.as_bytes()[1], 26);
        assert_eq!(selected.as_bytes()[22..28], [0, 0, 0, 0x0f, 0xac, 6]);
    }
}

#[test]
fn security_matching_admits_one_exact_mode() {
    let record = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0);
    assert!(matches_security(&record, LinkProtection::Ccmp));
    assert!(!matches_security(&record, LinkProtection::Open));
    let mut mixed = record;
    mixed.legacy_wpa = oer_protocols_ieee80211_wire::scan::ElementPresence::Present;
    assert!(!matches_security(&mixed, LinkProtection::Ccmp));
}

#[test]
fn a_psk_only_owner_never_selects_sae_or_an_open_network() {
    let transition = access_point_with_rsn(&[[0, 0x0f, 0xac, 8], [0, 0x0f, 0xac, 2]], 0x80);
    assert_eq!(
        select_association_rsn(&transition, StaSecurityPolicy::Wpa2)
            .unwrap()
            .negotiated_akm(),
        AssociationAkm::Psk
    );
    let sae = access_point_with_rsn(&[[0, 0x0f, 0xac, 8]], 0xc0);
    assert_eq!(
        select_association_rsn(&sae, StaSecurityPolicy::Wpa2),
        Err(StaSecurityError::UnsupportedAkm)
    );
}

#[test]
fn a_personal_selection_advertises_spp_and_the_protection_it_negotiates() {
    use oer_protocols_ieee80211_wire::security::{
        AssociationAkm, AssociationSecurity, SaePwe, Spp,
    };
    let psk = super::personal_rsn(
        AssociationAkm::Psk,
        (SppOffer::Nowhere, NameProtection::Nowhere),
        ManagementProtection::Disabled,
        GroupManagementSuite::Omitted,
    );
    // SPP A-MSDU capable only, no RSNXE.
    assert_eq!(&psk.as_bytes()[20..22], &[0, 4]);
    assert_eq!(psk.as_bytes().len(), 22);
    assert!(!psk.security().protects_management());

    let sae = super::personal_rsn(
        AssociationAkm::Sae(SaePwe::HashToElement),
        (SppOffer::RsnCapabilities, NameProtection::Nowhere),
        ManagementProtection::Required,
        GroupManagementSuite::Omitted,
    );
    // MFPC, MFPR and SPP A-MSDU capable, then the RSNXE announcing H2E.
    assert_eq!(&sae.as_bytes()[20..22], &[0xc0, 4]);
    assert_eq!(&sae.as_bytes()[22..], &SAE_RSNXE);
    let AssociationSecurity::Rsn(association) = sae.security() else {
        panic!("a personal association");
    };
    assert_eq!(association.spp, Spp::Negotiated);
    assert!(sae.security().protects_management());

    // Management protection without SAE: MFPC, no MFPR, no RSNXE.
    let psk_mfp = super::personal_rsn(
        AssociationAkm::PskSha256,
        (SppOffer::Nowhere, NameProtection::Nowhere),
        ManagementProtection::Capable,
        GroupManagementSuite::Omitted,
    );
    assert_eq!(&psk_mfp.as_bytes()[20..22], &[0x80, 4]);
    assert_eq!(psk_mfp.as_bytes().len(), 22);
}

/// The station asks for the name in Message 3 of an access point that offers it, by whichever key it joins, and shows
/// the bit to no other: one that has no RSNXE is shown none under a pre-shared key.
#[test]
fn the_name_in_message_3_is_asked_of_who_offers_it() {
    const SAE: [u8; 4] = [0, 0x0f, 0xac, 8];
    const PSK: [u8; 4] = [0, 0x0f, 0xac, 2];
    let asked = |akm, said: Option<RsnExtendedCapabilities>| {
        let mut record = access_point_with_rsn(&[akm], 0x80);
        if let Some(said) = said {
            record.set_rsnxe(rsnx_element(said).as_bytes()).unwrap();
        }
        let selected =
            select_association_rsn(&record, StaSecurityPolicy::Wpa2AndWpa3(EITHER)).unwrap();
        selected.as_bytes()[22..].to_vec()
    };
    let none = RsnExtendedCapabilities::NONE;
    let named = none.with_ssid_protection(true);
    assert_eq!(asked(PSK, None), []);
    assert_eq!(asked(PSK, Some(none)), []);
    assert_eq!(asked(PSK, Some(named)), [244, 3, 0x02, 0, 0x20]);
    // By the loop too, which has no name in its key.
    assert_eq!(asked(SAE, None), [244, 1, 0x20]);
    assert_eq!(asked(SAE, Some(none)), [244, 1, 0x20]);
    assert_eq!(asked(SAE, Some(named)), [244, 3, 0x22, 0, 0x20]);
}

/// An open profile takes an open network alone: none that has an RSN element, nor one of WPA.
#[test]
fn an_open_profile_takes_no_protected_network() {
    let open = |record: &ScanRecord| select_association_rsn(record, StaSecurityPolicy::Open);
    let mismatch = Err(StaSecurityError::SecurityModeMismatch);
    let protected = access_point_with_rsn(&[[0, 0x0f, 0xac, 2]], 0);
    assert_eq!(open(&protected), mismatch);
    let mut plain = ScanRecord::new(protected.bssid, crate::scan::tests::INTERVAL);
    assert!(open(&plain).is_ok());
    plain.legacy_wpa = oer_protocols_ieee80211_wire::scan::ElementPresence::Present;
    assert_eq!(open(&plain), mismatch);
    // Its Privacy bit is clear and it has the element all the same.
    let mut contradicts = ScanRecord::new(protected.bssid, crate::scan::tests::INTERVAL);
    contradicts.rsn_ie_count = 1;
    assert_eq!(open(&contradicts), mismatch);
}

/// A password with an identifier is one for hash to element alone: an access point without it is named so to a
/// station of SAE alone, and is joined by the pre-shared key where the profile and it have one.
#[test]
fn a_password_with_an_identifier_takes_no_hunting_and_pecking() {
    use StaSecurityPolicy::{Wpa2AndWpa3, Wpa3};
    const NAMED: SaeMethods = SaeMethods::HashToElement;
    let akm = |record: &ScanRecord, policy| {
        select_association_rsn(record, policy).map(|selected| selected.negotiated_akm())
    };
    let (sae, psk) = ([0, 0x0f, 0xac, 8], [0, 0x0f, 0xac, 2]);
    let mut both = access_point_with_rsn(&[sae, psk], MFPC);
    let mut alone = access_point_with_rsn(&[sae], MFPC);
    let none = Err(StaSecurityError::NoHashToElement);
    assert_eq!(akm(&both, Wpa3(NAMED)), none);
    assert_eq!(akm(&alone, Wpa3(NAMED)), none);
    assert_eq!(akm(&alone, Wpa2AndWpa3(NAMED)), none);
    assert_eq!(akm(&both, Wpa2AndWpa3(NAMED)), Ok(AssociationAkm::Psk));
    let hunting = Ok(AssociationAkm::Sae(SaePwe::HuntingAndPecking));
    assert_eq!(akm(&alone, Wpa3(EITHER)), hunting);
    for record in [&mut both, &mut alone] {
        record.set_rsnxe(&SAE_RSNXE).unwrap();
        for policy in [Wpa3(NAMED), Wpa2AndWpa3(NAMED)] {
            let hashed = Ok(AssociationAkm::Sae(SaePwe::HashToElement));
            assert_eq!(akm(record, policy), hashed);
        }
    }
}
