use super::*;
use oer_protocols_ieee80211_wire::management::CapabilityInformation;

const PSK: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];

/// PSK with MFPC and without MFPR, no PMKID and BIP-CMAC-128.
const PSK_ABLE: [u8; 28] = [
    0x30, 26, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0x80, 0, 0,
    0, 0, 0x0f, 0xac, 6,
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
        rsn_selection: ElementOccurrence::Absent,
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
    assert_eq!(AP_WPA2_RSN_ELEMENT, PSK_ABLE);
    assert_eq!(AP_WPA3_RSN_ELEMENT, SAE);
    // PSK, PSK by SHA-256 and SAE.
    assert_eq!(
        AP_WPA2_AND_WPA3_RSN_ELEMENT,
        [
            0x30, 34, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 3, 0, 0, 0x0f, 0xac, 2, 0,
            0x0f, 0xac, 6, 0, 0x0f, 0xac, 8, 0x80, 0, 0, 0, 0, 0x0f, 0xac, 6,
        ]
    );
    assert_eq!(
        ApSecurityPolicy::Wpa2AndWpa3(RsnOverriding::Without)
            .advertisement()
            .rsnxe(),
        AP_SAE_H2E_RSNX_ELEMENT.as_bytes()
    );
    assert_eq!(AP_SAE_H2E_RSNX_ELEMENT.as_bytes(), [244, 1, 0x20]);
    for policy in [
        ApSecurityPolicy::Open,
        ApSecurityPolicy::Wpa2,
        ApSecurityPolicy::Wpa2AndWpa3(RsnOverriding::Without),
        ApSecurityPolicy::Wpa2AndWpa3(RsnOverriding::With),
        ApSecurityPolicy::Wpa3,
    ] {
        assert_eq!(
            policy.advertisement().link_protection(),
            policy.link_protection()
        );
    }
}

#[test]
fn wpa2_admits_a_psk_client_and_keeps_its_exact_elements() {
    // Of one octet of capabilities and of three: what of them we do not know is kept with the rest.
    for rsnxe in [&[244, 1, 0x20][..], &[244, 3, 0x02, 0, 0x20]] {
        let admitted = admit_psk(&ApAssociationSecurityObservation {
            rsnxe: ElementOccurrence::Once(rsnxe),
            ..request(ElementOccurrence::Once(&PSK))
        })
        .unwrap();
        assert_eq!(admitted.ies.as_bytes(), [&PSK[..], rsnxe].concat());
        assert_eq!(admitted.management, FrameProtection::Unprotected);
    }
    // One that is able to protect its management frames does, whether it asks for it or not, and
    // whether it names the cipher or not.
    let mut asks = PSK_ABLE;
    asks[20] = 0xc0;
    for able in [
        &PSK_ABLE[..],
        &asks,
        &with_capabilities([0x80, 0]),
        &with_capabilities([0xc0, 0]),
    ] {
        let admitted = admit_psk(&request(ElementOccurrence::Once(able))).unwrap();
        assert_eq!(admitted.ies.as_bytes(), able);
        assert_eq!(admitted.management, FrameProtection::Protected);
    }
    // One capable of SPP takes the ordinary profile.
    assert!(wpa2(&with_capabilities([0, 0x04])));
    // The bits that asked for SPP by the edition of 2020 are reserved.
    assert!(wpa2(&with_capabilities([0, 0x0c])));
    assert!(wpa2(&with_capabilities([0, 0x08])));
}

#[test]
fn wpa2_refuses_what_it_does_not_offer() {
    // Protection that is asked for by one that is not able to, and by a cipher that is not ours.
    assert!(!wpa2(&with_capabilities([0x40, 0])));
    let mut gmac = PSK_ABLE;
    gmac[27] = 11;
    assert!(!wpa2(&gmac));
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
    for (element, rsnxe) in [
        (SAE, &[244, 1, 0x20][..]),
        (capable, &[244, 1, 0x20]),
        (SAE, &[244, 3, 0x22, 0, 0x20]),
    ] {
        let admitted = admit_sae(&ApAssociationSecurityObservation {
            rsnxe: ElementOccurrence::Once(rsnxe),
            ..request(ElementOccurrence::Once(&element))
        })
        .unwrap();
        assert_eq!(admitted.ies.as_bytes(), [&element[..], rsnxe].concat());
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
    // PSK, SAE beside PSK without protected management, a cut element and no
    // Privacy.
    let mixed = [
        0x30, 24, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 2, 0, 0, 0x0f, 0xac, 2, 0, 0x0f,
        0xac, 8, 0, 0,
    ];
    for refused in [&PSK[..], &mixed, &SAE[..27]] {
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
fn a_network_of_both_admits_by_the_one_suite_that_is_named() {
    let of = |suites: &[u8], capabilities: u8| {
        let mut element = std::vec![0x30, 0, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4];
        element.extend([u8::try_from(suites.len()).unwrap(), 0]);
        for suite in suites {
            element.extend([0, 0x0f, 0xac, *suite]);
        }
        element.extend([capabilities, 0]);
        element[1] = u8::try_from(element.len() - 2).unwrap();
        element
    };
    let by = |element: &[u8]| {
        admit_personal(
            &request(ElementOccurrence::Once(element)),
            RsnOverriding::Without,
        )
        .map(|admitted| match admitted {
            PersonalRequest::Psk(psk) => (Some(psk.suite), psk.management),
            PersonalRequest::Sae(_) => (None, FrameProtection::Protected),
        })
    };
    use FrameProtection::{Protected, Unprotected};
    assert_eq!(by(&of(&[2], 0)), Ok((Some(RsnApSuite::Psk), Unprotected)));
    assert_eq!(by(&of(&[2], 0x80)), Ok((Some(RsnApSuite::Psk), Protected)));
    let sha256 = Some(RsnApSuite::PskSha256);
    assert_eq!(by(&of(&[6], 0)), Ok((sha256, Unprotected)));
    assert_eq!(by(&of(&[6], 0xc0)), Ok((sha256, Protected)));
    assert_eq!(by(&of(&[8], 0x80)), Ok((None, Protected)));
    // SAE without protected management, two suites, and one that is not offered.
    for refused in [of(&[8], 0), of(&[2, 8], 0x80), of(&[24], 0x80)] {
        assert_eq!(by(&refused), Err(NotOffered));
    }
    // A WPA2 network offers no PSK by SHA-256.
    assert!(!wpa2(&of(&[6], 0x80)));
}

#[test]
fn a_network_that_overrides_its_element_shows_sae_beside_it() {
    let elements = ApSecurityPolicy::Wpa2AndWpa3(RsnOverriding::With).advertisement();
    assert_eq!(elements.rsne(), PSK);
    assert_eq!(elements.rsnxe(), []);
    let sae = [&[0xdd, 30, 0x50, 0x6f, 0x9a, 0x29][..], &SAE[2..]].concat();
    let extended = [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2b, 0x20];
    assert_eq!(elements.overriding(), [&sae[..], &extended].concat());
}

/// By which way a request to such a network is taken, by what it asks for and the element that it names.
#[test]
fn a_request_asks_for_what_the_element_that_it_names_says() {
    let mut sha256 = PSK;
    sha256[19] = 6;
    let able = with_capabilities([0x80, 0]);
    let requires = with_capabilities([0xc0, 0]);
    let rsnxe = [244, 1, 0x20];
    let named = [0, 1, 2, 3].map(|variant| [0xdd, 5, 0x50, 0x6f, 0x9a, 0x2c, variant]);
    let by = |element: &[u8], variant: Option<usize>| {
        let request = ApAssociationSecurityObservation {
            rsnxe: ElementOccurrence::Once(&rsnxe),
            rsn_selection: variant.map_or(ElementOccurrence::Absent, |variant| {
                ElementOccurrence::Once(&named[variant])
            }),
            ..request(ElementOccurrence::Once(element))
        };
        admit_personal(&request, RsnOverriding::With)
            .map(|admitted| match admitted {
                PersonalRequest::Psk(psk) => {
                    assert_eq!(psk.management, FrameProtection::Unprotected);
                    assert_eq!(psk.ies.as_bytes().ends_with(&named[0]), variant.is_some());
                    "psk"
                }
                // Whether it heard that the network has hash to element.
                PersonalRequest::Sae(sae) if sae.sae_h2e => "sae, heard",
                PersonalRequest::Sae(_) => "sae",
            })
            .ok()
    };
    for element in [&PSK[..], &able] {
        assert_eq!(by(element, None), Some("psk"));
        assert_eq!(by(element, Some(0)), Some("psk"));
        for other in [1, 2, 3] {
            assert_eq!(by(element, Some(other)), None);
        }
    }
    assert_eq!(by(&SAE, None), Some("sae"));
    assert_eq!(by(&SAE, Some(1)), Some("sae, heard"));
    for refused in [Some(0), Some(2), Some(3)] {
        assert_eq!(by(&SAE, refused), None);
    }
    // PSK by SHA-256 is not offered, nor is the protection that the element says nothing of.
    for refused in [&sha256[..], &requires] {
        assert_eq!(by(refused, None), None);
    }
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
