use super::*;
use crate::element::ElementId;

const CCMP: [u8; 4] = [0x00, 0x0f, 0xac, 4];
const PSK: [u8; 4] = [0x00, 0x0f, 0xac, 2];
const SAE: [u8; 4] = [0x00, 0x0f, 0xac, 8];
const BIP: [u8; 4] = [0x00, 0x0f, 0xac, 6];

/// Frame `body` as an RSN element.
fn element(body: &[u8]) -> ([u8; 64], usize) {
    let mut element = [0; 64];
    element[0] = ElementId::RSN.value();
    element[1] = body.len() as u8;
    element[2..2 + body.len()].copy_from_slice(body);
    (element, body.len() + 2)
}

/// Version, CCMP group, one CCMP pairwise and the given AKM list.
fn base_body(akms: &[[u8; 4]]) -> ([u8; 48], usize) {
    let mut body = [0; 48];
    let mut length = 0;
    let mut push = |bytes: &[u8]| {
        body[length..length + bytes.len()].copy_from_slice(bytes);
        length += bytes.len();
    };
    push(&RSN_VERSION.to_le_bytes());
    push(&CCMP);
    push(&1_u16.to_le_bytes());
    push(&CCMP);
    push(&(akms.len() as u16).to_le_bytes());
    for akm in akms {
        push(akm);
    }
    (body, length)
}

fn with_tail(akms: &[[u8; 4]], tail: &[u8]) -> ([u8; 64], usize) {
    let (mut body, length) = base_body(akms);
    body[length..length + tail.len()].copy_from_slice(tail);
    element(&body[..length + tail.len()])
}

#[test]
fn minimal_element_exposes_suites_without_optional_fields() {
    let (bytes, length) = with_tail(&[SAE, PSK], &[]);
    let parsed = RsnElement::parse(&bytes[..length]).unwrap();

    assert_eq!(
        parsed.group_data_cipher(),
        crate::security::rsn::CipherSuite::from_octets(CCMP)
    );
    assert!(
        parsed
            .pairwise_ciphers()
            .contains(crate::security::rsn::CipherSuite::from_octets(CCMP))
    );
    assert_eq!(parsed.akm_suites().len(), 2);
    assert!(
        parsed
            .akm_suites()
            .iter()
            .eq([AkmSuite::SAE, AkmSuite::PSK])
    );
    assert!(
        parsed
            .akm_suites()
            .contains(crate::security::rsn::AkmSuite::from_octets(PSK))
    );
    assert_eq!(parsed.capabilities(), None);
    assert_eq!(parsed.pmkid_count(), None);
    assert!(parsed.pmkids().next().is_none());
    assert_eq!(parsed.group_management_cipher(), None);
}

#[test]
fn complete_optional_tail_is_exposed_without_policy() {
    let mut tail = [0; 2 + 2 + RSN_PMKID_LEN + 4];
    tail[..2].copy_from_slice(
        &RsnCapabilities::NONE
            .with_mfpr(true)
            .with_mfpc(true)
            .to_bytes(),
    );
    tail[2..4].copy_from_slice(&1_u16.to_le_bytes());
    tail[4..4 + RSN_PMKID_LEN].fill(0xa5);
    tail[4 + RSN_PMKID_LEN..].copy_from_slice(&BIP);
    let (bytes, length) = with_tail(&[PSK], &tail);
    let parsed = RsnElement::parse(&bytes[..length]).unwrap();

    assert_eq!(
        parsed.capabilities(),
        Some(RsnCapabilities::NONE.with_mfpr(true).with_mfpc(true))
    );
    assert_eq!(parsed.pmkid_count(), Some(1));
    assert!(
        parsed
            .pmkids()
            .eq([Pmkid::from_octets([0xa5; RSN_PMKID_LEN])])
    );
    assert_eq!(
        parsed.group_management_cipher(),
        Some(CipherSuite::from_octets(BIP))
    );
}

#[test]
fn counted_views_preserve_every_entry_and_refuse_partial_pmkids() {
    for count in 0..=14_u16 {
        let (prefix, length) = base_body(&[SAE, PSK]);
        let mut body = prefix[..length].to_vec();
        body.extend_from_slice(&0_u16.to_le_bytes());
        body.extend_from_slice(&count.to_le_bytes());
        let expected: std::vec::Vec<_> = (0..count)
            .map(|index| [index as u8; RSN_PMKID_LEN])
            .collect();
        body.extend(expected.iter().flatten());
        let mut bytes = std::vec![ElementId::RSN.value(), body.len() as u8];
        bytes.extend_from_slice(&body);
        let parsed = RsnElement::parse(&bytes).unwrap();
        assert_eq!(parsed.pmkid_count(), Some(usize::from(count)));
        assert!(
            parsed
                .pmkids()
                .eq(expected.iter().copied().map(Pmkid::from_octets))
        );
        assert_eq!(parsed.akm_suites().len(), 2);
        assert!(
            parsed
                .akm_suites()
                .iter()
                .eq([AkmSuite::SAE, AkmSuite::PSK])
        );
        if count != 0 {
            for missing in 1..RSN_PMKID_LEN {
                let mut short = bytes[..bytes.len() - missing].to_vec();
                short[1] -= missing as u8;
                assert_eq!(RsnElement::parse(&short), Err(RsnSyntaxError::Malformed));
            }
        }
    }
}

#[test]
fn empty_suite_lists_are_syntactically_valid() {
    let mut body = [0; 10];
    body[..2].copy_from_slice(&RSN_VERSION.to_le_bytes());
    body[2..6].copy_from_slice(&CCMP);
    let (bytes, length) = element(&body);
    let parsed = RsnElement::parse(&bytes[..length]).unwrap();

    assert!(parsed.pairwise_ciphers().is_empty());
    assert!(parsed.akm_suites().is_empty());
}

#[test]
fn unknown_version_is_reported_before_the_body_layout() {
    let (bytes, length) = element(&[2, 0, 0xa5]);
    assert_eq!(
        RsnElement::parse(&bytes[..length]),
        Err(RsnSyntaxError::UnsupportedVersion)
    );
}

#[test]
fn incomplete_or_trailing_fields_are_malformed() {
    let mut truncated_pmkid = [0; 2 + 2 + RSN_PMKID_LEN - 1];
    truncated_pmkid[2..4].copy_from_slice(&1_u16.to_le_bytes());
    let tails: [&[u8]; 5] = [
        &[0xa5],
        &[0, 0, 0xa5],
        &truncated_pmkid,
        &[0, 0, 0, 0, 0x00, 0x0f, 0xac],
        &[0, 0, 0, 0, 0x00, 0x0f, 0xac, 6, 0xa5],
    ];
    for tail in tails {
        let (bytes, length) = with_tail(&[PSK], tail);
        assert_eq!(
            RsnElement::parse(&bytes[..length]),
            Err(RsnSyntaxError::Malformed)
        );
    }

    let (bytes, length) = with_tail(&[PSK], &[]);
    let mut short_list = bytes;
    short_list[1] -= 1;
    assert_eq!(
        RsnElement::parse(&short_list[..length - 1]),
        Err(RsnSyntaxError::Malformed)
    );
}

#[test]
fn header_must_name_an_rsn_element_of_exact_length() {
    let (bytes, length) = with_tail(&[PSK], &[]);
    let mut wrong_id = bytes;
    wrong_id[0] = 0xdd;
    assert_eq!(
        RsnElement::parse(&wrong_id[..length]),
        Err(RsnSyntaxError::Malformed)
    );
    assert_eq!(
        RsnElement::parse(&bytes[..length + 1]),
        Err(RsnSyntaxError::Malformed)
    );
    assert_eq!(RsnElement::parse(&[]), Err(RsnSyntaxError::Malformed));
}

fn rsn_element_parse_never_panics(count: usize) {
    let mut tail = [0; 2 + 2 + RSN_PMKID_LEN + 4];
    tail[..2].copy_from_slice(
        &RsnCapabilities::NONE
            .with_mfpr(true)
            .with_mfpc(true)
            .to_bytes(),
    );
    tail[2..4].copy_from_slice(&1_u16.to_le_bytes());
    tail[4..4 + RSN_PMKID_LEN].fill(0xa5);
    tail[4 + RSN_PMKID_LEN..].copy_from_slice(&BIP);
    let (complete, complete_length) = with_tail(&[PSK], &tail);
    let (minimal, minimal_length) = with_tail(&[SAE, PSK], &[]);
    let (capabilities, capabilities_length) = with_tail(&[PSK], &[0x80, 0]);
    let seeds: [&[u8]; 3] = [
        &complete[..complete_length],
        &minimal[..minimal_length],
        &capabilities[..capabilities_length],
    ];
    crate::fuzz::inputs(&seeds, count, 96, |element| {
        if let Ok(parsed) = RsnElement::parse(element) {
            let _ = parsed.group_data_cipher();
            let ciphers = parsed.pairwise_ciphers();
            let _ = (ciphers.len(), ciphers.is_empty());
            let _ = ciphers.contains(CipherSuite::CCMP_128);
            let akms = parsed.akm_suites();
            let _ = (akms.len(), akms.is_empty(), akms.contains(AkmSuite::PSK));
            let _ = akms.iter().map(Akm::from_suite_selector).count();
            let _ = parsed.capabilities();
            let _ = parsed.pmkid_count();
            let _ = parsed.pmkids().count();
            let _ = parsed.group_management_cipher();
        }
    });
}

#[test]
fn rsn_element_parse_never_panics_on_received_bytes() {
    rsn_element_parse_never_panics(crate::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn rsn_element_parse_never_panics_on_received_bytes_full() {
    rsn_element_parse_never_panics(crate::fuzz::FULL);
}

#[test]
fn single_suite_elements_round_trip_through_the_parser() {
    let element = rsn_single_suite_element(
        CipherSuite::CCMP_128,
        CipherSuite::CCMP_128,
        AkmSuite::PSK,
        RsnCapabilities::NONE.with_mfpc(true),
    );
    let parsed = RsnElement::parse(&element).unwrap();
    assert_eq!(parsed.group_data_cipher(), CipherSuite::CCMP_128);
    assert_eq!(parsed.pairwise_ciphers().len(), 1);
    assert!(parsed.pairwise_ciphers().contains(CipherSuite::CCMP_128));
    assert_eq!(parsed.akm_suites().len(), 1);
    assert!(parsed.akm_suites().contains(AkmSuite::PSK));
    assert_eq!(
        parsed.capabilities(),
        Some(RsnCapabilities::NONE.with_mfpc(true))
    );
    assert_eq!(parsed.pmkid_count(), None);
    assert_eq!(parsed.group_management_cipher(), None);

    let element = rsn_group_management_element(
        CipherSuite::CCMP_128,
        CipherSuite::CCMP_128,
        AkmSuite::SAE,
        RsnCapabilities::NONE.with_mfpr(true).with_mfpc(true),
        CipherSuite::BIP_CMAC_128,
    );
    let parsed = RsnElement::parse(&element).unwrap();
    assert!(parsed.akm_suites().contains(AkmSuite::SAE));
    assert_eq!(parsed.pmkid_count(), Some(0));
    assert_eq!(
        parsed.group_management_cipher(),
        Some(CipherSuite::BIP_CMAC_128)
    );
    // A truncated element is refused.
    assert_eq!(
        RsnElement::parse(&element[..element.len() - 1]).map(|_| ()),
        Err(RsnSyntaxError::Malformed)
    );
}

#[test]
fn a_one_octet_rsnxe_round_trips_and_a_short_one_is_refused() {
    let none = RsnExtendedCapabilities::NONE;
    let element = rsnx_element(none.with_sae_h2e(true));
    let element = element.as_bytes();
    assert_eq!(element, [244, 1, 0x20]);
    let read = rsnx_capabilities(element).unwrap();
    assert!(read.sae_h2e() && !read.spp_capable());
    assert!(!rsnx_capabilities(&[244, 1, 0]).unwrap().sae_h2e());
    assert_eq!(rsnx_capabilities(&element[..2]), None);
}

/// A capability of the second octet makes the element two octets of capabilities long, and its field
/// says so.
#[test]
fn an_rsnxe_is_as_long_as_its_capabilities_ask() {
    let spp = RsnExtendedCapabilities::NONE.with_spp_capable(true);
    assert_eq!(rsnx_element(spp).as_bytes(), [244, 2, 0x01, 0x40]);
    let both = rsnx_element(spp.with_sae_h2e(true));
    assert_eq!(both.as_bytes(), [244, 2, 0x21, 0x40]);
    let read = rsnx_capabilities(both.as_bytes()).unwrap();
    assert!(read.sae_h2e() && read.spp_capable());
    // A longer one of another's.
    let longer = rsnx_capabilities(&[244, 3, 0x02, 0x40, 0x20]).unwrap();
    assert!(!longer.sae_h2e() && longer.spp_capable() && longer.ssid_protection());
    // The third octet is there with a second one that says nothing.
    let named = rsnx_element(RsnExtendedCapabilities::NONE.with_ssid_protection(true));
    assert_eq!(named.as_bytes(), [244, 3, 0x02, 0, 0x20]);
    let read = rsnx_capabilities(named.as_bytes()).unwrap();
    assert!(read.ssid_protection() && !read.spp_capable() && !read.sae_h2e());
}

#[test]
fn an_akm_is_its_suite_and_another_suite_is_none() {
    for (akm, octets) in [
        (Akm::Psk, PSK),
        (Akm::PskSha256, [0x00, 0x0f, 0xac, 6]),
        (Akm::Sae, SAE),
    ] {
        assert_eq!(akm.suite_selector().octets(), octets);
        assert_eq!(
            Akm::from_suite_selector(AkmSuite::from_octets(octets)),
            Some(akm)
        );
    }
    for other in [CCMP, [0x00, 0x50, 0xf2, 2]] {
        assert_eq!(Akm::from_suite_selector(AkmSuite::from_octets(other)), None);
    }
}
