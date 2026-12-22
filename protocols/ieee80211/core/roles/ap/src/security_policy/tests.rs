use super::*;
use oer_protocols_ieee80211_wire::management::CapabilityInformation;

const PSK: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];

/// SAE with MFPC and MFPR, no PMKID and BIP-CMAC-128.
const SAE: [u8; 28] = [
    0x30, 26, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 8, 0xc0, 0, 0,
    0, 0, 0x0f, 0xac, 6,
];

const fn request<'a>(rsn_ie: ElementOccurrence<'a>) -> ApAssociationSecurityObservation<'a> {
    ApAssociationSecurityObservation {
        capability: CapabilityInformation::from_bytes([0x11, 0]),
        rsn_ie,
        rsnxe: ElementOccurrence::Absent,
        legacy_wpa: ElementPresence::Absent,
        information_elements: ElementList::Complete,
    }
}

/// [`PSK`] with its RSN Capabilities.
fn with_capabilities(capabilities: [u8; 2]) -> [u8; 22] {
    let mut element = PSK;
    element[20..].copy_from_slice(&capabilities);
    element
}

fn wpa2(rsn_ie: &[u8]) -> bool {
    admit_psk(&request(ElementOccurrence::Once(rsn_ie))).is_ok()
}

#[test]
fn the_personal_profile_advertises_its_recorded_element() {
    assert_eq!(AP_WPA2_PERSONAL_RSN_ELEMENT, PSK);
    assert_eq!(AP_WPA3_PERSONAL_RSN_ELEMENT, SAE);
    assert_eq!(AP_SAE_H2E_RSNX_ELEMENT, [244, 1, 0x20]);
    for policy in [
        ApSecurityPolicy::Open,
        ApSecurityPolicy::Wpa2Personal,
        ApSecurityPolicy::Wpa3Personal,
    ] {
        assert_eq!(
            policy.advertisement().link_protection(),
            policy.link_protection()
        );
    }
}

#[test]
fn wpa2_admits_a_psk_client_and_keeps_its_exact_elements() {
    let rsnxe = [244, 1, 0x20];
    let ies = admit_psk(&ApAssociationSecurityObservation {
        rsnxe: ElementOccurrence::Once(&rsnxe),
        ..request(ElementOccurrence::Once(&PSK))
    })
    .unwrap();
    assert_eq!(ies.as_bytes(), [&PSK[..], &rsnxe].concat());
    // A client able to protect its management frames or capable of SPP
    // takes the ordinary profile.
    assert!(wpa2(&with_capabilities([0x80, 0])));
    assert!(wpa2(&with_capabilities([0, 0x04])));
}

#[test]
fn wpa2_refuses_what_it_does_not_offer() {
    // Required management protection, required SPP, SPP required of nobody
    // capable.
    assert!(!wpa2(&with_capabilities([0xc0, 0])));
    assert!(!wpa2(&with_capabilities([0, 0x0c])));
    assert!(!wpa2(&with_capabilities([0, 0x08])));
    // SAE alone, a PMKID, a cut element.
    let mut sae = with_capabilities([0x80, 0]);
    sae[19] = 8;
    assert!(!wpa2(&sae));
    let mut pmkid = [0; 40];
    pmkid[..22].copy_from_slice(&PSK);
    pmkid[1] = 38;
    pmkid[22] = 1;
    assert!(!wpa2(&pmkid));
    assert!(!wpa2(&PSK[..21]));
    let refused = |request| admit_psk(&request) == Err(NotOffered);
    let good = request(ElementOccurrence::Once(&PSK));
    assert!(!refused(good));
    assert!(refused(request(ElementOccurrence::Absent)));
    assert!(refused(request(ElementOccurrence::Repeated)));
    assert!(refused(ApAssociationSecurityObservation {
        capability: CapabilityInformation::from_bytes([1, 0]),
        ..good
    }));
    assert!(refused(ApAssociationSecurityObservation {
        rsnxe: ElementOccurrence::Repeated,
        ..good
    }));
}

#[test]
fn wpa3_admits_sae_that_protects_its_management_and_nothing_else() {
    let mut capable = SAE;
    capable[20] = 0x80;
    let rsnxe = [244, 1, 0x20];
    for element in [SAE, capable] {
        let admitted = admit_sae(&ApAssociationSecurityObservation {
            rsnxe: ElementOccurrence::Once(&rsnxe),
            ..request(ElementOccurrence::Once(&element))
        })
        .unwrap();
        assert_eq!(admitted.ies.as_bytes(), [&element[..], &rsnxe].concat());
        assert!(admitted.sae_h2e);
    }
    for (rsnxe, h2e) in [
        (ElementOccurrence::Absent, false),
        (ElementOccurrence::Once(&[244, 1, 0]), false),
        (ElementOccurrence::Once(&[244, 0]), false),
        (ElementOccurrence::Once(&[244, 2, 0x21, 0]), true),
    ] {
        let request = ApAssociationSecurityObservation {
            rsnxe,
            ..request(ElementOccurrence::Once(&SAE))
        };
        assert_eq!(admit_sae(&request).map(|sae| sae.sae_h2e).ok(), Some(h2e));
    }
    // PSK, SAE beside PSK without protected management, SPP required, a cut
    // element and no Privacy.
    let mixed = [
        0x30, 24, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 2, 0, 0, 0x0f, 0xac, 2, 0, 0x0f,
        0xac, 8, 0, 0,
    ];
    let mut spp = SAE;
    spp[21] = 0x0c;
    for refused in [&PSK[..], &mixed, &spp, &SAE[..27]] {
        assert_eq!(
            admit_sae(&request(ElementOccurrence::Once(refused))).err(),
            Some(NotOffered)
        );
    }
    let mut mixed = mixed;
    mixed[24] = 0x80;
    assert!(admit_sae(&request(ElementOccurrence::Once(&mixed))).is_ok());
    assert_eq!(
        admit_sae(&ApAssociationSecurityObservation {
            capability: CapabilityInformation::from_bytes([1, 0]),
            ..request(ElementOccurrence::Once(&SAE))
        })
        .err(),
        Some(NotOffered)
    );
}

#[test]
fn an_open_bss_refuses_each_security_element_alone_and_no_bss_takes_wpa_or_a_cut_list() {
    let open = ApAssociationSecurityObservation {
        capability: CapabilityInformation::from_bytes([1, 0]),
        ..request(ElementOccurrence::Absent)
    };
    assert_eq!(admit_open(&open), Ok(()));
    let rsnxe = [244, 1, 0x20];
    for refused in [
        ApAssociationSecurityObservation {
            capability: CapabilityInformation::from_bytes([0x11, 0]),
            ..open
        },
        ApAssociationSecurityObservation {
            rsn_ie: ElementOccurrence::Once(&PSK),
            ..open
        },
        ApAssociationSecurityObservation {
            rsnxe: ElementOccurrence::Once(&rsnxe),
            ..open
        },
    ] {
        assert_eq!(admit_open(&refused), Err(NotOffered));
    }
    let psk = request(ElementOccurrence::Once(&PSK));
    let cut = |good| {
        [
            ApAssociationSecurityObservation {
                legacy_wpa: ElementPresence::Present,
                ..good
            },
            ApAssociationSecurityObservation {
                information_elements: ElementList::Truncated,
                ..good
            },
        ]
    };
    for refused in cut(open) {
        assert_eq!(admit_open(&refused), Err(NotOffered));
    }
    for refused in cut(psk) {
        assert_eq!(admit_psk(&refused), Err(NotOffered));
    }
}
