use super::*;

#[test]
fn fixed_rate_is_limited_to_recovered_control_traffic() {
    assert!(uses_fixed_per_packet_rate(
        ETHER_TYPE_EAPOL,
        ArpRate::Policy,
        None
    ));
    assert!(uses_fixed_per_packet_rate(
        ETHER_TYPE_WAPI,
        ArpRate::Policy,
        None
    ));
    assert!(uses_fixed_per_packet_rate(
        ETHER_TYPE_ARP,
        ArpRate::Fixed,
        None
    ));
    assert!(!uses_fixed_per_packet_rate(
        ETHER_TYPE_ARP,
        ArpRate::Policy,
        None
    ));
    assert!(uses_fixed_per_packet_rate(
        ETHER_TYPE_IPV4,
        ArpRate::Policy,
        Some((68, 67))
    ));
    assert!(uses_fixed_per_packet_rate(
        ETHER_TYPE_IPV4,
        ArpRate::Policy,
        Some((49152, 53))
    ));
    assert!(!uses_fixed_per_packet_rate(
        ETHER_TYPE_IPV4,
        ArpRate::Policy,
        Some((49152, 443))
    ));
}

#[test]
fn network_priority_uses_only_the_recovered_three_bits() {
    assert_eq!(user_priority(ETHER_TYPE_IPV4, Some(0xe0), None), 7);
    assert_eq!(user_priority(ETHER_TYPE_IPV6, None, Some(0xae00_0000)), 7);
    assert_eq!(user_priority(ETHER_TYPE_VENDOR_PRIORITY, None, None), 5);
    assert_eq!(user_priority(ETHER_TYPE_ARP, None, None), 0);
}

#[test]
fn wmm_downgrade_graph_is_finite_and_exact() {
    assert_eq!(apply_wmm_admission(7, [Admission::Free; 3]), 7);
    assert_eq!(
        apply_wmm_admission(7, [Admission::Required, Admission::Free, Admission::Free]),
        5
    );
    assert_eq!(
        apply_wmm_admission(
            7,
            [Admission::Required, Admission::Required, Admission::Free]
        ),
        0
    );
    assert_eq!(apply_wmm_admission(7, [Admission::Required; 3]), 1);
    assert_eq!(apply_wmm_admission(2, [Admission::Required; 3]), 2);
    assert_eq!(apply_wmm_admission(8, [Admission::Free; 3]), 7);
}

#[test]
fn default_ip_priority_ignores_ecn_version_and_flow_label() {
    for (services, priority) in [
        (0x03, 0),
        (0x27, 1),
        (0x4b, 2),
        (0x6f, 3),
        (0x93, 4),
        (0xb7, 5),
        (0xdb, 6),
        (0xff, 7),
    ] {
        assert_eq!(
            user_priority(ETHER_TYPE_IPV4, Some(services), None),
            priority
        );
        for version in [0, 6, 15] {
            for flow_label in [0, 0x000f_ffff] {
                let prefix =
                    (version * 0x1000_0000) + (u32::from(services) * 0x0010_0000) + flow_label;
                assert_eq!(user_priority(ETHER_TYPE_IPV6, None, Some(prefix)), priority);
            }
        }
    }
}

#[test]
fn protocol_words_are_the_ethertype_octets_read_little_endian() {
    assert_eq!(ETHER_TYPE_IPV4, 0x0008);
    assert_eq!(ETHER_TYPE_ARP, 0x0608);
    assert_eq!(ETHER_TYPE_EAPOL, 0x8e88);
    assert_eq!(ETHER_TYPE_WAPI, 0xb488);
    assert_eq!(ETHER_TYPE_IPV6, 0xdd86);
}
