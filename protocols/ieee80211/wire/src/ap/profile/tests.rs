use super::*;
use crate::{extensions::wmm::WmmAcParameters, qos::WmmAccessCategory};
use oer_protocols_ieee802_wire::Eui48;

pub(crate) const TEST_ADVERTISEMENT: crate::ap::profile::Advertisement = {
    use crate::{
        ap::profile::{Advertisement, LegacyRates},
        extensions::wmm::{WmmAcParameters, WmmParameterSet},
    };
    Advertisement::new(
        LegacyRates::DSSS_BASIC,
        crate::ht::HtLocalCapabilities::new(
            crate::ht::HtCapabilityInfo::from_bytes([0x6c, 0x10]),
            crate::ht::HtAmpduParameters::from_bytes([0x03]),
        ),
        WmmParameterSet::new(
            oer_portable_values_bounded::bits::U8::constant::<4>(),
            crate::extensions::wmm::Uapsd::NotSupported,
            [
                WmmAcParameters {
                    admission_control_mandatory: false,
                    aifsn: oer_portable_values_bounded::bits::U8::constant::<3>(),
                    ecw_min: oer_portable_values_bounded::bits::U8::constant::<4>(),
                    ecw_max: oer_portable_values_bounded::bits::U8::constant::<10>(),
                    txop_limit: crate::extensions::wmm::TxopLimit::new(0),
                },
                WmmAcParameters {
                    admission_control_mandatory: false,
                    aifsn: oer_portable_values_bounded::bits::U8::constant::<7>(),
                    ecw_min: oer_portable_values_bounded::bits::U8::constant::<4>(),
                    ecw_max: oer_portable_values_bounded::bits::U8::constant::<10>(),
                    txop_limit: crate::extensions::wmm::TxopLimit::new(0),
                },
                WmmAcParameters {
                    admission_control_mandatory: false,
                    aifsn: oer_portable_values_bounded::bits::U8::constant::<2>(),
                    ecw_min: oer_portable_values_bounded::bits::U8::constant::<3>(),
                    ecw_max: oer_portable_values_bounded::bits::U8::constant::<4>(),
                    txop_limit: crate::extensions::wmm::TxopLimit::new(94),
                },
                WmmAcParameters {
                    admission_control_mandatory: false,
                    aifsn: oer_portable_values_bounded::bits::U8::constant::<2>(),
                    ecw_min: oer_portable_values_bounded::bits::U8::constant::<2>(),
                    ecw_max: oer_portable_values_bounded::bits::U8::constant::<3>(),
                    txop_limit: crate::extensions::wmm::TxopLimit::new(47),
                },
            ],
        ),
        // ESS, Short Preamble and Short Slot Time. Privacy follows AP security.
        crate::management::CapabilityInformation::from_bytes([0x21, 0x04]),
    )
    .unwrap()
};

#[test]
fn wmm_parameters_round_trip_each_access_category_and_admission_bit() {
    use crate::extensions::wmm::parse_wmm_parameter_element;
    let categories = [
        WmmAcParameters {
            admission_control_mandatory: true,
            aifsn: oer_portable_values_bounded::bits::U8::constant::<9>(),
            ecw_min: oer_portable_values_bounded::bits::U8::constant::<2>(),
            ecw_max: oer_portable_values_bounded::bits::U8::constant::<7>(),
            txop_limit: crate::extensions::wmm::TxopLimit::new(513),
        },
        WmmAcParameters {
            admission_control_mandatory: false,
            aifsn: oer_portable_values_bounded::bits::U8::constant::<5>(),
            ecw_min: oer_portable_values_bounded::bits::U8::constant::<3>(),
            ecw_max: oer_portable_values_bounded::bits::U8::constant::<8>(),
            txop_limit: crate::extensions::wmm::TxopLimit::new(0),
        },
        WmmAcParameters {
            admission_control_mandatory: true,
            aifsn: oer_portable_values_bounded::bits::U8::constant::<2>(),
            ecw_min: oer_portable_values_bounded::bits::U8::constant::<4>(),
            ecw_max: oer_portable_values_bounded::bits::U8::constant::<9>(),
            txop_limit: crate::extensions::wmm::TxopLimit::new(23),
        },
        WmmAcParameters {
            admission_control_mandatory: false,
            aifsn: oer_portable_values_bounded::bits::U8::constant::<1>(),
            ecw_min: oer_portable_values_bounded::bits::U8::constant::<5>(),
            ecw_max: oer_portable_values_bounded::bits::U8::constant::<10>(),
            txop_limit: crate::extensions::wmm::TxopLimit::new(41),
        },
    ];
    let parameters = WmmParameterSet::new(
        oer_portable_values_bounded::bits::U8::constant::<11>(),
        crate::extensions::wmm::Uapsd::Supported,
        categories,
    );
    let element = parameters.element();
    let decoded = parse_wmm_parameter_element(&element).unwrap();
    assert_eq!(decoded.parameter_set_count.get(), 11);
    assert_eq!(decoded.uapsd, crate::extensions::wmm::Uapsd::Supported);
    for (category, expected) in [
        WmmAccessCategory::BestEffort,
        WmmAccessCategory::Background,
        WmmAccessCategory::Video,
        WmmAccessCategory::Voice,
    ]
    .into_iter()
    .zip(categories)
    {
        assert_eq!(decoded.access_category(category), expected);
        assert_eq!(parameters.access_category(category), expected);
    }
}

#[test]
fn beacon_association_and_peer_rate_admission_use_the_supplied_profile() {
    use crate::ap::{
        AP_ASSOCIATION_RESPONSE_LEN, ApAssociationAnswer, ApAssociationAsked, ApAssociationKind,
        ApAssociationResponse, ApManagementRequest, WmmInformation, parse_ap_management_request,
    };
    use crate::beacon::tests::{bss, written};
    let profile = Advertisement::new(
        LegacyRates::new(
            [crate::rates::AdvertisedRate::Basic(SupportedRate::Dsss1M); 8],
            [crate::rates::AdvertisedRate::Basic(SupportedRate::Dsss2M); 4],
        ),
        TEST_ADVERTISEMENT.ht,
        TEST_ADVERTISEMENT.wmm,
        crate::management::CapabilityInformation::from_bytes([0x01, 0x00]),
    )
    .unwrap();
    let protection = crate::protection::ApBssProtection {
        non_erp_present: true,
        erp: crate::protection::ErpProtection::new(
            crate::protection::ErpInformation::from_bytes([0])
                .with_use_protection(true)
                .with_barker(false),
        ),
        ht: crate::protection::HtOperationProtection::default(),
    };
    let address = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let bss = crate::beacon::ApBss {
        advertisement: &profile,
        protection,
        ..bss(&crate::security::BssSecurityElements::OPEN)
    };
    let beacon = written(&bss);
    assert_eq!(u16::from_le_bytes(beacon[34..36].try_into().unwrap()), 1);
    let mut response = [0; AP_ASSOCIATION_RESPONSE_LEN];
    ApAssociationResponse {
        he: None,
        advertisement: &profile,
        access_point: Eui48::new(address),
        peer: Eui48::new(peer),
        asked: ApAssociationAsked {
            kind: ApAssociationKind::Association,
            wmm: WmmInformation::Present,
        },
        answer: ApAssociationAnswer::Accepted(crate::management::AssociationId::new(1).unwrap()),
        sequence: crate::sequence::seq(0),
        channel: bss.channel.get(),
        country: bss.country,
        peer_ht: None,
        security: LinkProtection::Ccmp,
        elements: crate::security::BssSecurityElements::OPEN,
        protection,
    }
    .write(&mut response);
    assert_eq!(
        u16::from_le_bytes(response[24..26].try_into().unwrap()),
        0x0011
    );
    assert_eq!(response[48], 0x03);
    assert_eq!(&response[32..40], &[0x82; 8]);
    assert_eq!(&response[42..46], &[0x84; 4]);

    let mut request = [0; 33];
    request[4..10].copy_from_slice(&address);
    request[10..16].copy_from_slice(&peer);
    request[16..22].copy_from_slice(&address);
    request[28..].copy_from_slice(&[1, 3, 108, 0x82, 0x84]);
    assert!(matches!(
        parse_ap_management_request(&profile, &request, Eui48::new(address)),
        Some(ApManagementRequest::Association { legacy_rates, .. })
            if legacy_rates == crate::rates::of_rate_elements(
                &[2, 4],
                &[],
                crate::rates::RateSelection::All
            )
    ));
}

/// What the access point advertises is what a station reads of its two elements.
#[test]
fn the_advertised_sets_are_those_of_the_elements() {
    use crate::rates::{RateSelection, of_rate_elements};
    let rates = LegacyRates::DSSS_BASIC;
    let (supported, extended) = (rates.supported(), rates.extended());
    assert_eq!(supported, [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60]);
    assert_eq!(extended, [0x6c, 0x12, 0x24, 0x48]);
    let read = |selection| of_rate_elements(&supported, &extended, selection);
    assert_eq!(rates.all(), read(RateSelection::All));
    assert_eq!(rates.basic(), read(RateSelection::Basic));
}
