extern crate std;
use super::*;
use crate::ap::{
    ApManagementRequest, parse_ap_management_request, profile::tests::TEST_ADVERTISEMENT,
};
use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};

const AP: [u8; 6] = [2, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [2, 0, 0, 0, 0, 2];

/// The broadcast address.
const BROADCAST: [u8; 6] = [0xff; 6];

/// A Probe Request to `receiver`, the AP or broadcast.
fn request(ssid: &[u8], receiver: [u8; 6]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0; 24];
    frame[0] = 0x40;
    frame[4..10].copy_from_slice(&receiver);
    frame[10..16].copy_from_slice(&PEER);
    frame[16..22].fill(0xff);
    frame.extend_from_slice(&[0, ssid.len() as u8]);
    frame.extend_from_slice(ssid);
    frame
}

#[test]
fn accepts_broadcast_and_directed_discovery_without_association() {
    for receiver in [BROADCAST, AP] {
        for name in [b"".as_slice(), b"ap"] {
            let frame = request(name, receiver);
            assert_eq!(
                parse_ap_management_request(&TEST_ADVERTISEMENT, &frame, Eui48::new(AP)),
                Some(ApManagementRequest::Probe {
                    peer: IndividualAddress::new(Eui48::new(PEER)).unwrap(),
                    ssid: name
                })
            );
        }
    }
}

#[test]
fn rejects_foreign_addresses_and_malformed_or_ambiguous_requests() {
    let valid = request(b"ap", BROADCAST);
    let mut cases = std::vec::Vec::new();
    for offset in [4, 16] {
        let mut frame = valid.clone();
        frame[offset..offset + 6].copy_from_slice(&PEER);
        cases.push(frame);
    }
    let mut duplicate = valid.clone();
    duplicate.extend_from_slice(&[0, 0]);
    cases.push(duplicate);
    let mut truncated = valid.clone();
    truncated.extend_from_slice(&[1, 4, 1]);
    cases.push(truncated);
    cases.push(valid[..24].to_vec());
    cases.push(request(&[b'a'; 33], BROADCAST));
    for (offset, mask) in [(0, 1), (1, 0x40), (1, 4), (22, 1), (10, 1)] {
        let mut frame = valid.clone();
        frame[offset] |= mask;
        cases.push(frame);
    }
    for frame in cases {
        assert!(parse_ap_management_request(&TEST_ADVERTISEMENT, &frame, Eui48::new(AP)).is_none());
    }
}

#[test]
fn a_probe_asks_for_the_network_by_its_name_or_the_wildcard() {
    let ssid = Ssid::new(b"ap").unwrap();
    for (requested, asks) in [
        (&b""[..], true),
        (b"ap", true),
        (b"a", false),
        (b"ap2", false),
        (b"foreign", false),
    ] {
        assert_eq!(matches_ssid(&ssid, requested), asks, "{requested:?}");
    }
}

fn probe_parsers_never_panic(count: usize) {
    let broadcast = request(b"", BROADCAST);
    let directed = request(b"ap", AP);
    let seeds: [&[u8]; 2] = [&broadcast[24..], &directed[24..]];
    crate::fuzz::inputs(&seeds, count, 160, |bytes| {
        let _ = ssid(bytes);
        let _ = matches_ssid(&Ssid::new(b"ap").unwrap(), bytes);
    });
}

#[test]
fn probe_parsers_never_panic_on_received_bytes() {
    probe_parsers_never_panic(crate::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn probe_parsers_never_panic_on_received_bytes_full() {
    probe_parsers_never_panic(crate::fuzz::FULL);
}

#[test]
fn an_ssid_needs_complete_elements_and_one_bounded_ssid() {
    assert_eq!(ssid(&[0, 2, b'a', b'p', 1, 1, 0x82]), Some(&b"ap"[..]));
    assert_eq!(ssid(&[0, 0]), Some(&b""[..]));
    for elements in [
        &[][..],
        &[0],
        &[0, 3, b'a', b'p'],
        &[0, 2, b'a', b'p', 1],
        &[0, 1, b'a', 0, 1, b'b'],
        &[1, 1, 0x82],
    ] {
        assert_eq!(ssid(elements), None);
    }
    let mut long = std::vec![0, 33];
    long.extend_from_slice(&[b'a'; 33]);
    assert_eq!(ssid(&long), None);
}
