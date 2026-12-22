use super::*;
use oer_protocols_ieee80211_wire::management::CapabilityInformation;

const PSK: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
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
    ApSecurityPolicy::Wpa2Personal
        .admit(request(ElementOccurrence::Once(rsn_ie)))
        .is_ok()
}

#[test]
fn the_personal_profile_advertises_its_recorded_element() {
    assert_eq!(AP_WPA2_PERSONAL_RSN_ELEMENT, PSK);
    for policy in [ApSecurityPolicy::Open, ApSecurityPolicy::Wpa2Personal] {
        assert_eq!(
            policy.advertisement().link_protection(),
            policy.link_protection()
        );
    }
}

#[test]
fn wpa2_admits_a_psk_client_and_keeps_its_exact_elements() {
    let rsnxe = [244, 1, 0x20];
    let admitted = ApSecurityPolicy::Wpa2Personal
        .admit(ApAssociationSecurityObservation {
            rsnxe: ElementOccurrence::Once(&rsnxe),
            ..request(ElementOccurrence::Once(&PSK))
        })
        .unwrap();
    let AdmittedSecurity::Psk(ies) = admitted else {
        panic!("a WPA2 association has RSN elements");
    };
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
    let refused = |request| ApSecurityPolicy::Wpa2Personal.admit(request) == Err(NotOffered);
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
fn an_open_bss_refuses_each_security_element_alone_and_no_bss_takes_wpa_or_a_cut_list() {
    let open = ApAssociationSecurityObservation {
        capability: CapabilityInformation::from_bytes([1, 0]),
        ..request(ElementOccurrence::Absent)
    };
    let admit = |request| ApSecurityPolicy::Open.admit(request);
    assert_eq!(admit(open), Ok(AdmittedSecurity::Open));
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
        assert_eq!(admit(refused), Err(NotOffered));
    }
    for (policy, good) in [
        (ApSecurityPolicy::Open, open),
        (
            ApSecurityPolicy::Wpa2Personal,
            request(ElementOccurrence::Once(&PSK)),
        ),
    ] {
        assert!(policy.admit(good).is_ok());
        for refused in [
            ApAssociationSecurityObservation {
                legacy_wpa: ElementPresence::Present,
                ..good
            },
            ApAssociationSecurityObservation {
                information_elements: ElementList::Truncated,
                ..good
            },
        ] {
            assert_eq!(policy.admit(refused), Err(NotOffered));
        }
    }
}
