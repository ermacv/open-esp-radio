use super::*;
use crate::frame::QosAckPolicy;

const DESTINATION: [u8; 6] = [0x10, 0x11, 0x12, 0x13, 0x14, 0x15];
const SOURCE: [u8; 6] = [0x20, 0x21, 0x22, 0x23, 0x24, 0x25];
const BSSID: [u8; 6] = [0x30, 0x31, 0x32, 0x33, 0x34, 0x35];
const AP_MAC: [u8; 6] = [0x40, 0x41, 0x42, 0x43, 0x44, 0x45];

const fn msdu(destination: [u8; 6]) -> MsduHeader {
    MsduHeader {
        destination: Eui48::new(destination),
        source: Eui48::new(SOURCE),
        ether_type: EtherType::new(0x0800),
    }
}

#[test]
fn station_qos_header_matches_the_recovered_plan() {
    let plan = plan_data_encapsulation(
        DataInterfaceRole::Station,
        Eui48::new(BSSID),
        Eui48::new(AP_MAC),
        msdu(DESTINATION),
        WmmUserPriority::UP7,
        PeerQos::Qos,
        QosAckPolicy::Normal,
    );
    assert_eq!(plan.header_len.get(), 26);
    assert_eq!(&plan.header[..2], &[0x88, 0x01]);
    assert_eq!(&plan.header[4..10], &BSSID);
    assert_eq!(&plan.header[10..16], &SOURCE);
    assert_eq!(&plan.header[16..22], &DESTINATION);
    assert_eq!(&plan.header[24..26], &[7, 0]);
    assert_eq!(plan.access_category, WmmAccessCategory::Voice);
    assert_eq!(plan.he_control, DataHeControl::Disabled);
}

#[test]
fn hardware_bsr_sets_order_without_moving_dma_payload() {
    let plan = plan_data_encapsulation_with_he_control(
        DataInterfaceRole::Station,
        Eui48::new(BSSID),
        Eui48::new(AP_MAC),
        msdu(DESTINATION),
        WmmUserPriority::UP0,
        PeerQos::Qos,
        QosAckPolicy::Normal,
        DataHeControl::HardwareGeneratedBufferStatusReport,
    )
    .unwrap();
    assert_eq!(&plan.header[..2], &[0x88, 0x81]);
    assert_eq!(plan.header_len.get(), IEEE80211_QOS_DATA_HEADER_LEN);
    assert_eq!(
        plan.he_control,
        DataHeControl::HardwareGeneratedBufferStatusReport
    );
    assert!(
        plan_data_encapsulation_with_he_control(
            DataInterfaceRole::Station,
            Eui48::new(BSSID),
            Eui48::new(AP_MAC),
            msdu(DESTINATION),
            WmmUserPriority::UP0,
            PeerQos::NonQos,
            QosAckPolicy::Normal,
            DataHeControl::HardwareGeneratedBufferStatusReport,
        )
        .is_err()
    );
}

#[test]
fn station_decapsulation_reverses_from_ds_rfc1042_data() {
    let plan = plan_data_encapsulation(
        DataInterfaceRole::AccessPoint,
        Eui48::new(BSSID),
        Eui48::new(BSSID),
        msdu(DESTINATION),
        WmmUserPriority::UP0,
        PeerQos::NonQos,
        QosAckPolicy::Normal,
    );
    let header_length = plan.header_len.get();
    let payload = [1, 2, 3, 4];
    let mut mpdu = [0_u8; 64];
    mpdu[..header_length].copy_from_slice(&plan.header[..header_length]);
    mpdu[header_length..header_length + LLC_SNAP_HEADER_LEN].copy_from_slice(&plan.llc_snap);
    mpdu[header_length + LLC_SNAP_HEADER_LEN..header_length + LLC_SNAP_HEADER_LEN + payload.len()]
        .copy_from_slice(&payload);
    let mpdu_length = header_length + LLC_SNAP_HEADER_LEN + payload.len();
    let mut frames =
        decapsulate_data_frames(DataInterfaceRole::Station, &mpdu[..mpdu_length]).unwrap();
    let decoded = frames.next().unwrap().unwrap();
    assert_eq!(decoded.destination, Eui48::new(DESTINATION));
    assert_eq!(decoded.source, Eui48::new(SOURCE));
    assert_eq!(decoded.ether_type, EtherType::new(0x0800));
    assert_eq!(decoded.payload, payload);
}

#[test]
fn protected_station_decapsulation_accepts_a_separate_ccmp_header() {
    let payload = [1, 2, 3, 4];
    let mut mpdu = [0_u8; 64];
    mpdu[0] = IEEE80211_DATA;
    mpdu[1] = IEEE80211_FROM_DS | 0x40;
    mpdu[4..10].copy_from_slice(&DESTINATION);
    mpdu[10..16].copy_from_slice(&BSSID);
    mpdu[16..22].copy_from_slice(&SOURCE);
    let ccmp_offset = IEEE80211_LEGACY_DATA_HEADER_LEN;
    let llc_offset = ccmp_offset + 8;
    mpdu[ccmp_offset + 3] = 0x20;
    mpdu[llc_offset..llc_offset + LLC_SNAP_HEADER_LEN]
        .copy_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x06]);
    mpdu[llc_offset + LLC_SNAP_HEADER_LEN..llc_offset + LLC_SNAP_HEADER_LEN + payload.len()]
        .copy_from_slice(&payload);
    let mpdu_length = llc_offset + LLC_SNAP_HEADER_LEN + payload.len();
    let mut frames =
        decapsulate_data_frames(DataInterfaceRole::Station, &mpdu[..mpdu_length]).unwrap();
    assert!(!frames.is_amsdu());
    let frame = frames.next().unwrap().unwrap();
    assert_eq!(frame.destination, Eui48::new(DESTINATION));
    assert_eq!(frame.source, Eui48::new(SOURCE));
    assert_eq!(frame.ether_type, EtherType::new(0x0806));
    assert_eq!(frame.payload, payload);
    assert!(frames.next().is_none());
}

#[test]
fn station_amsdu_iterator_removes_subframe_length_llc_and_padding() {
    let mut mpdu = [0_u8; 96];
    mpdu[0] = IEEE80211_QOS_DATA;
    mpdu[1] = IEEE80211_FROM_DS;
    mpdu[24] = IEEE80211_QOS_AMSDU_PRESENT;
    let mut offset = IEEE80211_QOS_DATA_HEADER_LEN;

    mpdu[offset..offset + 6].copy_from_slice(&DESTINATION);
    mpdu[offset + 6..offset + 12].copy_from_slice(&SOURCE);
    mpdu[offset + 12..offset + 14].copy_from_slice(&10_u16.to_be_bytes());
    mpdu[offset + 14..offset + 22].copy_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x00]);
    mpdu[offset + 22..offset + 24].copy_from_slice(&[1, 2]);
    offset += 24;

    mpdu[offset..offset + 6].copy_from_slice(&[0xff; 6]);
    mpdu[offset + 6..offset + 12].copy_from_slice(&SOURCE);
    mpdu[offset + 12..offset + 14].copy_from_slice(&11_u16.to_be_bytes());
    mpdu[offset + 14..offset + 22].copy_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x06]);
    mpdu[offset + 22..offset + 25].copy_from_slice(&[3, 4, 5]);
    offset += 25;

    let mut frames = decapsulate_data_frames(DataInterfaceRole::Station, &mpdu[..offset]).unwrap();
    assert!(frames.is_amsdu());
    let unified_first = frames.next().unwrap().unwrap();
    assert_eq!(unified_first.destination, Eui48::new(DESTINATION));
    assert_eq!(unified_first.source, Eui48::new(SOURCE));
    assert_eq!(unified_first.ether_type, EtherType::new(0x0800));
    assert_eq!(unified_first.payload, &[1, 2]);
    let unified_second = frames.next().unwrap().unwrap();
    assert_eq!(unified_second.destination, Eui48::new([0xff; 6]));
    assert_eq!(unified_second.ether_type, EtherType::new(0x0806));
    assert_eq!(unified_second.payload, &[3, 4, 5]);
    assert!(frames.next().is_none());

    // Payload iteration is shared; only the DS direction is role policy.
    let mut ap_mpdu = mpdu;
    ap_mpdu[1] = IEEE80211_TO_DS;
    let mut ap_frames =
        decapsulate_data_frames(DataInterfaceRole::AccessPoint, &ap_mpdu[..offset]).unwrap();
    assert!(ap_frames.is_amsdu());
    assert_eq!(ap_frames.next().unwrap().unwrap().payload, &[1, 2]);
    assert_eq!(ap_frames.next().unwrap().unwrap().payload, &[3, 4, 5]);
    assert!(ap_frames.next().is_none());
}

#[test]
fn amsdu_bit_flip_cannot_inject_a_second_msdu() {
    for (role, direction) in [
        (DataInterfaceRole::Station, IEEE80211_FROM_DS),
        (DataInterfaceRole::AccessPoint, IEEE80211_TO_DS),
    ] {
        for protected in [false, true] {
            let mut mpdu = [0_u8; 96];
            mpdu[0] = IEEE80211_QOS_DATA;
            mpdu[1] = direction | if protected { 0x40 } else { 0 };
            mpdu[4..10].copy_from_slice(&DESTINATION);
            mpdu[10..16].copy_from_slice(&BSSID);
            mpdu[16..22].copy_from_slice(&SOURCE);
            let offset = IEEE80211_QOS_DATA_HEADER_LEN + if protected { 8 } else { 0 };

            // An ordinary LLC/SNAP MSDU whose attacker-controlled data also
            // forms two valid A-MSDU subframes. Flipping only the outer QoS
            // bit must not expose the injected second Ethernet packet.
            let payload = &mut mpdu[offset..offset + 48];
            payload[..8].copy_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00]);
            payload[12..14].copy_from_slice(&10_u16.to_be_bytes());
            payload[14..22].copy_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00]);
            payload[22..24].copy_from_slice(&[1, 2]);
            payload[24..30].copy_from_slice(&DESTINATION);
            payload[30..36].copy_from_slice(&SOURCE);
            payload[36..38].copy_from_slice(&10_u16.to_be_bytes());
            payload[38..46].copy_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x06]);
            payload[46..48].copy_from_slice(&[0xde, 0xad]);

            let mut ordinary = decapsulate_data_frames(role, &mpdu[..offset + 48]).unwrap();
            assert!(!ordinary.is_amsdu());
            assert_eq!(
                ordinary.next().unwrap().unwrap().payload,
                &mpdu[offset + 8..offset + 48]
            );
            assert!(ordinary.next().is_none());

            mpdu[24] = IEEE80211_QOS_AMSDU_PRESENT;
            assert!(matches!(
                decapsulate_data_frames(role, &mpdu[..offset + 48]),
                Err(DataDecapError::InvalidAmsduDestination)
            ));

            // A real aggregate using the same body remains decodable. The
            // refusal is specific to the LLC-aliasing destination.
            mpdu[offset..offset + 6].copy_from_slice(&DESTINATION);
            let mut genuine = decapsulate_data_frames(role, &mpdu[..offset + 48]).unwrap();
            assert!(genuine.is_amsdu());
            assert_eq!(genuine.next().unwrap().unwrap().payload, [1, 2]);
            assert_eq!(genuine.next().unwrap().unwrap().payload, [0xde, 0xad]);
            assert!(genuine.next().is_none());
        }
    }
}

#[test]
fn decapsulation_rejects_role_mismatch_and_non_snap_payload() {
    let mut mpdu = [0_u8; 40];
    mpdu[0] = IEEE80211_QOS_DATA;
    mpdu[1] = IEEE80211_FROM_DS;
    mpdu[26..34].copy_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x00]);
    let refused = |role, mpdu: &[u8]| decapsulate_data_frames(role, mpdu).err();
    assert_eq!(
        refused(DataInterfaceRole::AccessPoint, &mpdu),
        Some(DataDecapError::RoleMismatch)
    );
    assert_eq!(refused(DataInterfaceRole::Station, &mpdu), None);
    mpdu[26] = 0;
    assert_eq!(
        refused(DataInterfaceRole::Station, &mpdu),
        Some(DataDecapError::InvalidLlcSnap)
    );
}

/// An ordinary MSDU from the AP to the station, as the AP plans it.
fn ordinary_mpdu() -> std::vec::Vec<u8> {
    let plan = plan_data_encapsulation(
        DataInterfaceRole::AccessPoint,
        Eui48::new(BSSID),
        Eui48::new(BSSID),
        msdu(DESTINATION),
        WmmUserPriority::UP5,
        PeerQos::Qos,
        QosAckPolicy::Normal,
    );
    let mut mpdu = plan.header[..plan.header_len.get()].to_vec();
    mpdu.extend_from_slice(&plan.llc_snap);
    mpdu.extend_from_slice(&[1, 2, 3, 4]);
    mpdu
}

/// A protected non-QoS MSDU from the AP with its CCMP header.
fn protected_mpdu() -> std::vec::Vec<u8> {
    let mut mpdu = std::vec![IEEE80211_DATA, IEEE80211_FROM_DS | 0x40, 0, 0];
    for address in [DESTINATION, BSSID, SOURCE] {
        mpdu.extend_from_slice(&address);
    }
    mpdu.extend_from_slice(&[0, 0, 1, 0, 0, 0x20, 0, 0, 0, 0]);
    mpdu.extend_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0, 0x08, 0x06, 1, 2, 3, 4]);
    mpdu
}

/// A QoS A-MSDU from the AP with two subframes, the first padded.
fn amsdu_mpdu() -> std::vec::Vec<u8> {
    let mut mpdu = std::vec![IEEE80211_QOS_DATA, IEEE80211_FROM_DS, 0, 0];
    for address in [DESTINATION, BSSID, SOURCE] {
        mpdu.extend_from_slice(&address);
    }
    mpdu.extend_from_slice(&[0, 0, IEEE80211_QOS_AMSDU_PRESENT, 0]);
    mpdu.extend_from_slice(&DESTINATION);
    mpdu.extend_from_slice(&SOURCE);
    mpdu.extend_from_slice(&[0, 10, 0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00, 1, 2]);
    mpdu.extend_from_slice(&[0xff; 6]);
    mpdu.extend_from_slice(&SOURCE);
    mpdu.extend_from_slice(&[0, 11, 0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x06, 3, 4, 5]);
    mpdu
}

fn decapsulate_all(mpdu: &[u8]) {
    for role in [DataInterfaceRole::Station, DataInterfaceRole::AccessPoint] {
        if let Ok(frames) = decapsulate_data_frames(role, mpdu) {
            let _ = frames.is_amsdu();
            for frame in frames {
                let Ok(frame) = frame else { break };
                let _ = frame.header();
            }
        }
    }
}

fn run_decapsulation(count: usize) {
    let seeds = [ordinary_mpdu(), protected_mpdu(), amsdu_mpdu()];
    let seeds: std::vec::Vec<&[u8]> = seeds.iter().map(std::vec::Vec::as_slice).collect();
    crate::fuzz::inputs(&seeds, count, 128, decapsulate_all);
}

#[test]
fn decapsulation_never_panics() {
    for (mpdu, count) in [
        (ordinary_mpdu(), 1),
        (protected_mpdu(), 1),
        (amsdu_mpdu(), 2),
    ] {
        let frames = decapsulate_data_frames(DataInterfaceRole::Station, &mpdu).unwrap();
        assert_eq!(frames.count(), count);
    }
    run_decapsulation(crate::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn decapsulation_never_panics_full() {
    run_decapsulation(crate::fuzz::FULL);
}

fn run_amsdu_body(count: usize) {
    let amsdu = amsdu_mpdu();
    crate::fuzz::inputs(&[&amsdu[26..]], count, 128, |body| {
        if let Ok(subframes) = aggregate_payload(body) {
            for subframe in subframes {
                let _ = subframe.map(|subframe| subframe.payload.len());
            }
        }
    });
}

#[test]
fn amsdu_subframes_never_panic() {
    run_amsdu_body(crate::fuzz::QUICK);
}

#[test]
#[ignore = "the full run"]
fn amsdu_subframes_never_panic_full() {
    run_amsdu_body(crate::fuzz::FULL);
}

// SOURCE: Linux v6.12 net/wireless/util.c ieee80211_amsdu_to_8023s
// purges all queued subframes when any later subframe is malformed.
// Behavioral reference only; no Linux code is incorporated.
#[test]
fn a_malformed_later_amsdu_subframe_exposes_no_valid_prefix() {
    let valid = amsdu_mpdu();
    for corruption in 0..3 {
        let mut frame = valid.clone();
        match corruption {
            0 => {
                frame.pop();
            }
            1 => {
                frame[62..64].copy_from_slice(&2u16.to_be_bytes());
            }
            _ => {
                frame[64] = 0;
            }
        }
        let mut delivered = 0;
        if let Ok(frames) = decapsulate_data_frames(DataInterfaceRole::Station, &frame) {
            for parts in frames {
                if parts.is_err() {
                    break;
                }
                delivered += 1;
            }
        }
        assert_eq!(delivered, 0, "malformed tail {corruption}");
    }
}

/// A frame that ends within its LLC/SNAP header, or a protected one within its CCMP header, is
/// refused.
#[test]
fn a_frame_that_ends_within_its_headers_is_refused() {
    let whole = |mpdu: &[u8]| decapsulate_data_frames(DataInterfaceRole::Station, mpdu).is_ok();
    let ordinary = ordinary_mpdu();
    let protected = protected_mpdu();
    for length in 0..=ordinary.len() {
        assert_eq!(
            whole(&ordinary[..length]),
            length >= 26 + LLC_SNAP_HEADER_LEN
        );
    }
    for length in 0..=protected.len() {
        assert_eq!(
            whole(&protected[..length]),
            length >= 24 + 8 + LLC_SNAP_HEADER_LEN
        );
    }
}

/// An MSDU keeps its Ethernet frame's addresses and EtherType, each in its
/// place.
#[test]
fn an_msdu_is_named_by_its_ethernet_header() {
    let ethernet = EthernetHeader {
        destination: Eui48::new([2, 0, 0, 0, 0, 0x10]),
        source: Eui48::new([2, 0, 0, 0, 0, 1]),
        ether_type: EtherType::EAPOL,
    };
    let msdu = MsduHeader::from(ethernet);
    assert_eq!(msdu.destination, ethernet.destination);
    assert_eq!(msdu.source, ethernet.source);
    assert_eq!(msdu.ether_type, ethernet.ether_type);
}
