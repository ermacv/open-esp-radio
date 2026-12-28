use super::*;

#[test]
fn erp_information_round_trips_protection_and_membership_bits() {
    let erp = ErpProtection::new(ErpInformation::from_bytes([0x07]));
    assert!(erp.use_protection());
    assert!(erp.long_preamble_required());
    assert_eq!(erp.information().to_bytes(), [0x06]);
    assert_eq!(
        ErpProtection::new(ErpInformation::from_bytes([0]).with_use_protection(true))
            .information()
            .with_non_erp(true)
            .to_bytes(),
        [0x03]
    );
    let (used, barker) = (
        ErpProtection::new(ErpInformation::from_bytes([0x02])),
        ErpProtection::new(ErpInformation::from_bytes([0x04])),
    );
    assert_eq!(used.or(barker), erp);
    assert_eq!(barker.or(ErpProtection::NONE), barker);
}

#[test]
fn ht_operation_protection_encodes_mode_and_non_greenfield_bits() {
    let protection = HtOperationProtection {
        mode: HtProtectionMode::TwentyMhz,
        non_greenfield_present: true,
    };
    assert_eq!(protection.information().to_bytes(), [0x06]);
    assert_eq!(protection.information().mode(), HtProtectionMode::TwentyMhz);
}

fn erp_information(elements: &[u8]) -> Result<std::vec::Vec<u8>, ErpElementsError> {
    ErpElements::parse(elements).map(|erp| {
        erp.information()
            .map(|information| information.to_bytes()[0])
            .collect()
    })
}

#[test]
fn erp_elements_keep_every_value_in_frame_order() {
    assert_eq!(erp_information(&[]), Ok(std::vec![]));
    assert_eq!(
        erp_information(&[42, 1, 0x02, 42, 1, 0x00]),
        Ok(std::vec![0x02, 0x00])
    );
    assert_eq!(
        erp_information(&[42, 1, 0x00, 42, 1, 0x02]),
        Ok(std::vec![0x00, 0x02])
    );
    // Other elements stay opaque, even when their bodies look like ERP.
    assert_eq!(
        erp_information(&[0, 3, 42, 1, 0x02, 42, 1, 0x04, 221, 0]),
        Ok(std::vec![0x04])
    );
    // Many repeats: every one is kept.
    let many: std::vec::Vec<u8> = (0..100).flat_map(|i| [42, 1, i]).collect();
    assert_eq!(
        erp_information(&many).unwrap(),
        (0..100).collect::<std::vec::Vec<u8>>()
    );
}

#[test]
fn damaged_elements_are_refused_when_the_view_is_made() {
    // An ERP element of another length is no ERP Information.
    assert_eq!(
        erp_information(&[42, 2, 0x02, 0x02]),
        Err(ErpElementsError::ErpLength)
    );
    assert_eq!(
        erp_information(&[42, 0, 42, 1, 0x02]),
        Err(ErpElementsError::ErpLength)
    );
    // A Length beyond the elements, or a lone trailing octet.
    assert_eq!(
        erp_information(&[42, 1, 0x02, 0, 9, 1]),
        Err(ErpElementsError::MalformedElements)
    );
    assert_eq!(
        erp_information(&[42, 1, 0x02, 0]),
        Err(ErpElementsError::MalformedElements)
    );
}
