use super::*;

#[test]
fn fixed_rate_is_limited_to_recovered_control_traffic() {
    assert!(uses_fixed_per_packet_rate(
        EtherType::EAPOL,
        ArpRate::Policy,
        None
    ));
    assert!(uses_fixed_per_packet_rate(
        EtherType::WAPI,
        ArpRate::Policy,
        None
    ));
    assert!(uses_fixed_per_packet_rate(
        EtherType::ARP,
        ArpRate::Fixed,
        None
    ));
    assert!(!uses_fixed_per_packet_rate(
        EtherType::ARP,
        ArpRate::Policy,
        None
    ));
    assert!(uses_fixed_per_packet_rate(
        EtherType::IPV4,
        ArpRate::Policy,
        Some((68, 67))
    ));
    assert!(uses_fixed_per_packet_rate(
        EtherType::IPV4,
        ArpRate::Policy,
        Some((49152, 53))
    ));
    assert!(!uses_fixed_per_packet_rate(
        EtherType::IPV4,
        ArpRate::Policy,
        Some((49152, 443))
    ));
}

#[test]
fn network_priority_uses_only_the_recovered_three_bits() {
    assert_eq!(
        user_priority(EtherType::IPV4, Some(DsField::from_bytes([0xe0])), None),
        WmmUserPriority::UP7
    );
    assert_eq!(
        user_priority(
            EtherType::IPV6,
            None,
            Some(Ipv6HeaderPrefix::from_bytes([0xae, 0x00]))
        ),
        WmmUserPriority::UP7
    );
    assert_eq!(
        user_priority(VENDOR_PRIORITY, None, None),
        WmmUserPriority::UP5
    );
    assert_eq!(
        user_priority(EtherType::ARP, None, None),
        WmmUserPriority::UP0
    );
}

#[test]
fn wmm_downgrade_graph_is_finite_and_exact() {
    assert_eq!(
        apply_wmm_admission(WmmUserPriority::UP7, [Admission::Free; 3]),
        WmmUserPriority::UP7
    );
    assert_eq!(
        apply_wmm_admission(
            WmmUserPriority::UP7,
            [Admission::Required, Admission::Free, Admission::Free]
        ),
        WmmUserPriority::UP5
    );
    assert_eq!(
        apply_wmm_admission(
            WmmUserPriority::UP7,
            [Admission::Required, Admission::Required, Admission::Free]
        ),
        WmmUserPriority::UP0
    );
    assert_eq!(
        apply_wmm_admission(WmmUserPriority::UP7, [Admission::Required; 3]),
        WmmUserPriority::UP1
    );
    assert_eq!(
        apply_wmm_admission(WmmUserPriority::UP2, [Admission::Required; 3]),
        WmmUserPriority::UP2
    );
}

#[test]
fn default_ip_priority_ignores_ecn_version_and_flow_label() {
    for (services, priority) in [
        (0x03, WmmUserPriority::UP0),
        (0x27, WmmUserPriority::UP1),
        (0x4b, WmmUserPriority::UP2),
        (0x6f, WmmUserPriority::UP3),
        (0x93, WmmUserPriority::UP4),
        (0xb7, WmmUserPriority::UP5),
        (0xdb, WmmUserPriority::UP6),
        (0xff, WmmUserPriority::UP7),
    ] {
        assert_eq!(
            user_priority(EtherType::IPV4, Some(DsField::from_bytes([services])), None),
            priority
        );
        for version in [0, 0x60, 0xf0] {
            for flow_label in [0, 0x0f] {
                let prefix = Ipv6HeaderPrefix::from_bytes([
                    version | services >> 4,
                    services << 4 | flow_label,
                ]);
                assert_eq!(user_priority(EtherType::IPV6, None, Some(prefix)), priority);
            }
        }
    }
}

#[test]
fn the_vendor_s_marker_is_the_same_in_either_order() {
    let octets = VENDOR_PRIORITY.octets();
    assert_eq!(u16::from_le_bytes(octets), u16::from_be_bytes(octets));
}
