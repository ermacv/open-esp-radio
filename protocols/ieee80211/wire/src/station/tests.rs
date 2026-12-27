use super::*;
use crate::channel_switch::OperatingClassSaid;
use crate::data::MsduParts;
use crate::security::{AssociationAkm, AssociationSecurity, Pmkid, RsnAssociation, SaePwe, Spp};
use crate::sequence::seq;
use crate::station_beacon::HtOperationSaid;
use oer_protocols_ieee802_wire::{EtherType, IndividualAddress};

const LOCAL: [u8; 6] = [0x02, 0, 0, 0x12, 0x34, 0x56];
const BSSID: [u8; 6] = [0x30, 0x05, 0x5c, 0x11, 0x22, 0x33];

fn own(octets: [u8; 6]) -> crate::address::OwnAddress {
    crate::address::OwnAddress::new(
        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(octets)).unwrap(),
    )
}

fn bss(octets: [u8; 6]) -> crate::address::Bssid {
    crate::address::Bssid::new(
        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(octets)).unwrap(),
    )
    .unwrap()
}

/// The MSDU fields of a fixture written as DA, SA, EtherType and payload.
fn msdu(frame: &[u8]) -> MsduParts<'_> {
    MsduParts {
        destination: Eui48::new(frame[..6].try_into().unwrap()),
        source: Eui48::new(frame[6..12].try_into().unwrap()),
        ether_type: EtherType::new(u16::from_be_bytes([frame[12], frame[13]])),
        payload: &frame[14..],
    }
}

fn authentication_response(status_code: u16) -> [u8; 30] {
    let mut frame = [0_u8; 30];
    frame[0..2].copy_from_slice(&OPEN_AUTHENTICATION_FRAME_CONTROL.to_bytes());
    frame[4..10].copy_from_slice(&LOCAL);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame[26..28].copy_from_slice(&2_u16.to_le_bytes());
    frame[28..30].copy_from_slice(&status_code.to_le_bytes());
    frame
}

#[test]
fn encodes_open_authentication_request() {
    let mut output = [0xa5; 32];
    let length = OpenAuthenticationRequest {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        sequence_number: seq(0x123),
    }
    .encode(&mut output)
    .unwrap()
    .len();
    assert_eq!(length, 30);
    assert_eq!(&output[0..2], &[0xb0, 0]);
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[10..16], &LOCAL);
    assert_eq!(&output[16..22], &BSSID);
    assert_eq!(&output[22..24], &[0x30, 0x12]);
    assert_eq!(&output[24..30], &[0, 0, 1, 0, 0, 0]);
    assert_eq!(output[30], 0xa5);
}

#[test]
fn encodes_sta_action_frame_around_owned_body() {
    let body = [3, 1, 7, 0, 0, 0x02, 0x04, 0, 0];
    let mut output = [0xa5; 40];
    let length = StaManagementFrame {
        subtype: StaManagementSubtype::Action,
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        sequence_number: seq(0x123),
        body: &body,
    }
    .encode(&mut output)
    .unwrap()
    .len();
    assert_eq!(length, 33);
    assert_eq!(&output[0..2], &[0xd0, 0]);
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[10..16], &LOCAL);
    assert_eq!(&output[16..22], &BSSID);
    assert_eq!(&output[22..24], &[0x30, 0x12]);
    assert_eq!(&output[24..33], &body);
    assert_eq!(output[33], 0xa5);
}

#[test]
fn encodes_protected_action_frame_with_its_ccmp_header() {
    let body = [8, 1, 0x12, 0x34];
    let ccmp_header = [5, 0, 0, 0x20, 0, 0, 0, 0];
    let mut output = [0xa5; 40];
    let length = StaProtectedManagementFrame {
        subtype: StaManagementSubtype::Action,
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        sequence_number: seq(0x123),
        ccmp_header,
        body: &body,
    }
    .encode(&mut output)
    .unwrap()
    .len();
    // Hardware appends the MIC after the body.
    assert_eq!(length, 36);
    assert_eq!(&output[0..2], &[0xd0, 0x40]);
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[10..16], &LOCAL);
    assert_eq!(&output[22..24], &[0x30, 0x12]);
    assert_eq!(&output[24..32], &ccmp_header);
    assert_eq!(&output[32..36], &body);
    assert_eq!(output[36], 0xa5);
}

#[test]
fn a_deauthentication_carries_its_reason_plain_or_protected() {
    let reason = 3_u16.to_le_bytes();
    let mut output = [0xa5; 40];
    let length = StaManagementFrame {
        subtype: StaManagementSubtype::Deauthentication,
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        sequence_number: seq(0x10),
        body: &reason,
    }
    .encode(&mut output)
    .unwrap()
    .len();
    assert_eq!(length, 26);
    assert_eq!(
        parse_sta_disconnect(
            &output[..length],
            crate::address::OwnAddress::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap()
            ),
            crate::address::Bssid::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap()
            )
            .unwrap(),
        ),
        None,
        "the station's own Deauthentication is not addressed to it"
    );
    assert_eq!(&output[0..2], &[0xc0, 0]);
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[24..26], &reason);

    let ccmp_header = [5, 0, 0, 0x20, 0, 0, 0, 0];
    let length = StaProtectedManagementFrame {
        subtype: StaManagementSubtype::Deauthentication,
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        sequence_number: seq(0x11),
        ccmp_header,
        body: &reason,
    }
    .encode(&mut output)
    .unwrap()
    .len();
    assert_eq!(length, 34);
    assert_eq!(&output[0..2], &[0xc0, 0x40]);
    assert_eq!(&output[24..32], &ccmp_header);
    assert_eq!(&output[32..34], &reason);
}

#[test]
fn sae_authentication_frames_round_trip() {
    let body = [0x13, 0x00, 0xaa, 0xbb];
    let mut output = [0xa5; 40];
    let length = SaeAuthenticationFrame {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        sequence_number: seq(0x123),
        transaction: crate::management::AuthenticationTransaction::SAE_COMMIT,
        status_code: crate::status::StatusCode::SAE_HASH_TO_ELEMENT,
        body: &body,
    }
    .encode(&mut output)
    .unwrap()
    .len();
    assert_eq!(length, 34);
    assert_eq!(&output[0..2], &[0xb0, 0]);
    assert_eq!(&output[24..30], &[3, 0, 1, 0, 126, 0]);
    assert_eq!(&output[30..34], &body);

    // The access point's reply swaps the addresses.
    let mut reply = output;
    reply[4..10].copy_from_slice(&LOCAL);
    reply[10..16].copy_from_slice(&BSSID);
    reply[26] = 2;
    assert_eq!(
        parse_sae_authentication(&reply[..length], Eui48::new(LOCAL), Eui48::new(BSSID)),
        Some(SaeAuthentication {
            transaction: crate::management::AuthenticationTransaction::SAE_CONFIRM,
            status_code: crate::status::StatusCode::SAE_HASH_TO_ELEMENT,
            body: &body,
        })
    );
    reply[24] = 0;
    assert_eq!(
        parse_sae_authentication(&reply[..length], Eui48::new(LOCAL), Eui48::new(BSSID)),
        None
    );
}

#[test]
fn parses_only_matching_open_authentication_response() {
    let frame = authentication_response(17);
    assert_eq!(
        parse_open_authentication_response(&frame, Eui48::new(LOCAL), Eui48::new(BSSID)),
        Some(OpenAuthenticationResponse {
            status_code: crate::status::StatusCode::DENIED_NO_MORE_STAS
        })
    );
    assert_eq!(
        parse_open_authentication_response(&frame, Eui48::new([0; 6]), Eui48::new(BSSID)),
        None
    );
}

/// Each field that names the exchange refuses the frame alone.
#[test]
fn an_authentication_of_another_exchange_is_not_read() {
    // Frame Control, Address 1 to 3, algorithm, transaction.
    for (octet, sae) in [
        (0, true),
        (4, true),
        (10, true),
        (16, true),
        (24, true),
        (26, false),
    ] {
        let mut open = authentication_response(0);
        open[octet] ^= 0x10;
        assert_eq!(
            parse_open_authentication_response(&open, Eui48::new(LOCAL), Eui48::new(BSSID)),
            None,
            "{octet}"
        );
        let mut equals = authentication_response(0);
        equals[24] = 3;
        equals[octet] ^= 0x10;
        assert_eq!(
            parse_sae_authentication(&equals, Eui48::new(LOCAL), Eui48::new(BSSID)).is_none(),
            sae,
            "{octet}"
        );
    }
}

#[test]
fn disconnect_parser_checks_receiver_bss_geometry_and_protection() {
    use crate::address::{Bssid, OwnAddress};
    let local = OwnAddress::new(IndividualAddress::new(Eui48::new(LOCAL)).unwrap());
    let bssid = Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap();
    for (control, kind) in [
        (
            DEAUTHENTICATION_FRAME_CONTROL,
            StaDisconnectKind::Deauthentication,
        ),
        (
            DISASSOCIATION_FRAME_CONTROL,
            StaDisconnectKind::Disassociation,
        ),
    ] {
        let mut frame = [0_u8; MANAGEMENT_HEADER_LEN + 2];
        frame[..2].copy_from_slice(&control.to_bytes());
        frame[4..10].copy_from_slice(&LOCAL);
        frame[10..16].copy_from_slice(&BSSID);
        frame[16..22].copy_from_slice(&BSSID);
        frame[24..26].copy_from_slice(&7_u16.to_le_bytes());
        let expected = Some(StaDisconnect {
            kind,
            reason_code: crate::status::ReasonCode::INVALID_CLASS3_FRAME,
        });
        assert_eq!(parse_sta_disconnect(&frame, local, bssid), expected);
        let mut broadcast = frame;
        broadcast[4..10].fill(0xff);
        assert_eq!(parse_sta_disconnect(&broadcast, local, bssid), expected);
        for (offset, value) in [(4, 4), (4, 1), (10, 4), (16, 4), (22, 1)] {
            let mut foreign = frame;
            foreign[offset] = value;
            assert_eq!(parse_sta_disconnect(&foreign, local, bssid), None);
        }
        for bits in [1, 4, 8, 0x100, 0x200, 0x400, 0x4000] {
            let mut invalid = frame;
            invalid[..2]
                .copy_from_slice(&(u16::from_le_bytes(control.to_bytes()) | bits).to_le_bytes());
            assert_eq!(parse_sta_disconnect(&invalid, local, bssid), None);
        }
        for length in 0..frame.len() {
            assert_eq!(parse_sta_disconnect(&frame[..length], local, bssid), None);
        }
    }
}

#[test]
fn he_ul_mu_power_rejects_a_rate_above_the_reference() {
    assert_eq!(
        HeUlMuPowerCapability::from_rate_power_indices([20, 20, 20, 19, 19, 21, 18, 16, 15, 20,]),
        Err(HeUlMuPowerCapabilityError::HigherPowerThanRate16 { rate: 21 })
    );
}

#[test]
fn sta_data_frame_encodes_to_ds_llc_snap() {
    let mut output = [0; 64];
    let len = StaOpenDataFrame {
        priority: crate::qos::WmmUserPriority::UP7,
        peer_qos: crate::data::PeerQos::NonQos,
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 3, 4, 5, 6, 7]))
                .unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([
                0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
            ]))
            .unwrap(),
        )
        .unwrap(),
        destination: Eui48::new([0x20, 0x21, 0x22, 0x23, 0x24, 0x25]),
        sequence_number: seq(0x123),
        ether_type: EtherType::new(0x888e),
        payload: &[1, 2, 3],
    }
    .encode(&mut output)
    .unwrap()
    .len();
    assert_eq!(len, 35);
    assert_eq!(&output[..2], &[0x08, 0x01]);
    assert_eq!(&output[4..10], &[0x10, 0x11, 0x12, 0x13, 0x14, 0x15]);
    assert_eq!(&output[10..16], &[2, 3, 4, 5, 6, 7]);
    assert_eq!(&output[16..22], &[0x20, 0x21, 0x22, 0x23, 0x24, 0x25]);
    assert_eq!(&output[24..32], &[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e]);
    assert_eq!(&output[32..len], &[1, 2, 3]);
}

#[test]
fn protected_data_frame_selects_the_recovered_legacy_or_qos_layout() {
    let mut output = [0; 64];
    let frame = StaProtectedDataFrame {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 3, 4, 5, 6, 7]))
                .unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([
                0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
            ]))
            .unwrap(),
        )
        .unwrap(),
        destination: Eui48::new([0x20, 0x21, 0x22, 0x23, 0x24, 0x25]),
        sequence_number: seq(0x123),
        user_priority: crate::qos::WmmUserPriority::UP7,
        peer_qos: crate::data::PeerQos::Qos,
        ccmp_header: [3, 0, 0, 0x20, 0, 0, 0, 0],
        ether_type: EtherType::new(0x888e),
        payload: &[1, 2, 3],
    };
    let len = frame.encode(&mut output).unwrap().len();
    assert_eq!(len, 45);
    assert_eq!(&output[..2], &[0x88, 0x41]);
    assert_eq!(&output[24..26], &[7, 0]);
    assert_eq!(&output[26..34], &[3, 0, 0, 0x20, 0, 0, 0, 0]);
    assert_eq!(&output[34..42], &[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e]);
    assert_eq!(&output[42..len], &[1, 2, 3]);

    let len = StaProtectedDataFrame {
        peer_qos: crate::data::PeerQos::NonQos,
        ..frame
    }
    .encode(&mut output)
    .unwrap()
    .len();
    assert_eq!(len, 43);
    assert_eq!(&output[..2], &[0x08, 0x41]);
    assert_eq!(&output[24..32], &[3, 0, 0, 0x20, 0, 0, 0, 0]);
    assert_eq!(&output[32..40], &[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e]);
    assert_eq!(&output[40..len], &[1, 2, 3]);
}

#[test]
fn protected_data_frame_fully_overwrites_a_reused_dma_slot() {
    let frame = StaProtectedDataFrame {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 3, 4, 5, 6, 7]))
                .unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([
                0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
            ]))
            .unwrap(),
        )
        .unwrap(),
        destination: Eui48::new([0x20, 0x21, 0x22, 0x23, 0x24, 0x25]),
        sequence_number: seq(0x123),
        user_priority: crate::qos::WmmUserPriority::UP7,
        peer_qos: crate::data::PeerQos::Qos,
        ccmp_header: [3, 0, 0, 0x20, 0, 0, 0, 0],
        ether_type: EtherType::new(0x888e),
        payload: &[1, 2, 3],
    };
    let mut zeroed = [0_u8; 64];
    let mut reused = [0xa5_u8; 64];

    let zeroed_len = frame.encode(&mut zeroed).unwrap().len();
    let reused_len = frame.encode(&mut reused).unwrap().len();

    assert_eq!(reused_len, zeroed_len);
    assert_eq!(&reused[..reused_len], &zeroed[..zeroed_len]);
}

#[test]
fn protected_he_control_keeps_ccmp_immediately_after_qos() {
    let mut output = [0xa5; 64];
    let len = StaProtectedDataFrame {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([2, 3, 4, 5, 6, 7]))
                .unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new([
                0x10, 0x11, 0x12, 0x13, 0x14, 0x15,
            ]))
            .unwrap(),
        )
        .unwrap(),
        destination: Eui48::new([0x20, 0x21, 0x22, 0x23, 0x24, 0x25]),
        sequence_number: seq(0x123),
        user_priority: crate::qos::WmmUserPriority::UP0,
        peer_qos: crate::data::PeerQos::Qos,
        ccmp_header: [3, 0, 0, 0x20, 0, 0, 0, 0],
        ether_type: EtherType::new(0x0806),
        payload: &[1, 2, 3],
    }
    .encode_with_he_control(
        DataHeControl::HardwareGeneratedBufferStatusReport,
        &mut output,
    )
    .unwrap()
    .len();

    assert_eq!(len, 45);
    assert_eq!(&output[..2], &[0x88, 0xc1]);
    assert_eq!(&output[26..34], &[3, 0, 0, 0x20, 0, 0, 0, 0]);
    assert_eq!(&output[34..42], &[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x06]);
    assert_eq!(&output[42..len], &[1, 2, 3]);
}

#[test]
fn protected_amsdu_encodes_two_msdus_and_round_trips() {
    let first = [
        0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 2, 3, 4, 5, 6, 7, 0x08, 0x00, 1, 2, 3,
    ];
    let second = [
        0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 8, 9, 10, 11, 12, 13, 0x88, 0xb5, 4, 5, 6,
    ];
    let msdus = [msdu(&first), msdu(&second)];
    let mut output = [0_u8; 96];
    assert_eq!(sta_protected_amsdu_frame_length(&msdus), Ok(87));
    let length = StaProtectedAmsduFrame {
        source: own([2, 3, 4, 5, 6, 7]),
        bssid: bss([0x10, 0x11, 0x12, 0x13, 0x14, 0x15]),
        sequence_number: seq(0x123),
        user_priority: crate::qos::WmmUserPriority::UP7,
        ccmp_header: [3, 0, 0, 0x20, 0, 0, 0, 0],
        msdus: &msdus,
    }
    .encode(&mut output)
    .unwrap()
    .len();

    assert_eq!(length, 87);
    assert_eq!(&output[..2], &[0x88, 0x41]);
    assert_eq!(&output[24..26], &[0x87, 0]);
    assert_eq!(&output[26..34], &[3, 0, 0, 0x20, 0, 0, 0, 0]);
    assert_eq!(&output[34..40], &first[..6]);
    assert_eq!(&output[40..46], &first[6..12]);
    assert_eq!(&output[46..48], &[0, 11]);
    assert_eq!(&output[48..56], &[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00]);
    assert_eq!(&output[56..59], &[1, 2, 3]);
    assert_eq!(&output[59..62], &[0, 0, 0]);

    let mut subframes =
        crate::data::decapsulate_data_frames(DataInterfaceRole::AccessPoint, &output[..length])
            .unwrap();
    let first_decoded = subframes.next().unwrap().unwrap();
    assert_eq!(first_decoded.destination.octets(), first[..6]);
    assert_eq!(first_decoded.source.octets(), first[6..12]);
    assert_eq!(first_decoded.ether_type, EtherType::new(0x0800));
    assert_eq!(first_decoded.payload, &[1, 2, 3]);
    let second_decoded = subframes.next().unwrap().unwrap();
    assert_eq!(second_decoded.destination.octets(), second[..6]);
    assert_eq!(second_decoded.source.octets(), second[6..12]);
    assert_eq!(second_decoded.ether_type, EtherType::new(0x88b5));
    assert_eq!(second_decoded.payload, &[4, 5, 6]);
    assert!(subframes.next().is_none());
}

#[test]
fn protected_amsdu_fully_overwrites_a_reused_output_slot() {
    let first = [
        0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 2, 3, 4, 5, 6, 7, 0x08, 0x00, 1, 2, 3,
    ];
    let second = [
        0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 8, 9, 10, 11, 12, 13, 0x88, 0xb5, 4, 5, 6,
    ];
    let msdus = [msdu(&first), msdu(&second)];
    let encoded = StaProtectedAmsduFrame {
        source: own([2, 3, 4, 5, 6, 7]),
        bssid: bss([0x10, 0x11, 0x12, 0x13, 0x14, 0x15]),
        sequence_number: seq(0x123),
        user_priority: crate::qos::WmmUserPriority::UP7,
        ccmp_header: [3, 0, 0, 0x20, 0, 0, 0, 0],
        msdus: &msdus,
    };
    let mut zeroed = [0_u8; 96];
    let mut reused = [0xa5_u8; 96];
    let zeroed_length = encoded.encode(&mut zeroed).unwrap().len();
    let reused_length = encoded.encode(&mut reused).unwrap().len();

    assert_eq!(zeroed_length, reused_length);
    assert_eq!(
        &zeroed[..zeroed_length],
        &reused[..reused_length],
        "every returned byte, including A-MSDU padding, must be initialized"
    );
    assert_eq!(&reused[59..62], &[0, 0, 0]);
    assert!(
        reused[reused_length..].iter().all(|byte| *byte == 0xa5),
        "the encoder must not touch capacity beyond the returned frame"
    );

    let previous = reused;
    let refreshed_length = StaProtectedAmsduFrame {
        sequence_number: seq(0x456),
        ccmp_header: [9, 0, 0, 0x20, 0, 0, 0, 0],
        ..encoded
    }
    .refresh_header(&mut reused)
    .unwrap()
    .len();
    assert_eq!(refreshed_length, reused_length);
    assert_eq!(&reused[22..24], &(0x456_u16 << 4).to_le_bytes());
    assert_eq!(&reused[26..34], &[9, 0, 0, 0x20, 0, 0, 0, 0]);
    assert_eq!(
        &reused[34..reused_length],
        &previous[34..reused_length],
        "refresh must retain the already encoded A-MSDU body"
    );
}

#[test]
fn protected_amsdu_rejects_the_unadvertised_large_class() {
    let payload = [0_u8; 1_986];
    let large = MsduParts {
        destination: Eui48::new([0; 6]),
        source: Eui48::new([0; 6]),
        ether_type: EtherType::new(0),
        payload: &payload,
    };
    let frames = [large, large];
    assert_eq!(
        sta_protected_amsdu_frame_length(&frames),
        Err(StationFrameError::AmsduTooLong {
            length: 4_016,
            maximum: HT_AMSDU_BASELINE_MAX_LEN,
        })
    );
    assert_eq!(
        StaProtectedAmsduFrame {
            source: own([2, 3, 4, 5, 6, 7]),
            bssid: bss([0x10, 0x11, 0x12, 0x13, 0x14, 0x15]),
            sequence_number: seq(1),
            user_priority: crate::qos::WmmUserPriority::UP0,
            ccmp_header: [0; CCMP_HEADER_LEN],
            msdus: &frames,
        }
        .encode(&mut [0_u8; 4_096]),
        Err(StationFrameError::AmsduTooLong {
            length: 4_016,
            maximum: HT_AMSDU_BASELINE_MAX_LEN,
        })
    );
}

#[test]
fn parses_association_response_and_masks_aid() {
    let mut frame = [0_u8; 60];
    frame[0] = 0x10;
    frame[4..10].copy_from_slice(&LOCAL);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame[24..26].copy_from_slice(&0x0431_u16.to_le_bytes());
    frame[28..30].copy_from_slice(&0xc02a_u16.to_le_bytes());
    frame[30..58].copy_from_slice(&[
        45, 26, 0x20, 0, 0, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
    ]);
    let response =
        parse_association_response(&frame[..58], Eui48::new(LOCAL), Eui48::new(BSSID)).unwrap();
    assert_eq!(response.status_code, crate::status::StatusCode::SUCCESS);
    assert_eq!(response.association_id.aid().get(), 42);
    assert!(
        response
            .ht_peer
            .unwrap()
            .supports_short_guard_interval(crate::channel::ChannelWidth::Mhz20)
    );
    assert_eq!(response.ht_operation, HtOperationSaid::Nothing);
    assert_eq!(response.class, OperatingClassSaid::Nothing);
    assert!(response.wmm());

    // How the network operates, and its class.
    let mut frame = frame[..58].to_vec();
    let mut operation = [0; 24];
    operation[..5].copy_from_slice(&[61, 22, 6, 0x05, 0x02]);
    frame.extend_from_slice(&operation);
    frame.extend_from_slice(&[59, 2, 83, 81]);
    let response =
        parse_association_response(&frame, Eui48::new(LOCAL), Eui48::new(BSSID)).unwrap();
    assert_eq!(
        response.ht_operation,
        HtOperationSaid::Operates {
            width: crate::channel::ChannelWidth::Mhz40Above,
            protection: crate::protection::HtProtectionMode::TwentyMhz,
        }
    );
    assert!(matches!(response.class, OperatingClassSaid::Operates(class) if class.is_40_mhz()));
}

#[test]
fn association_response_retains_complete_wmm_parameters() {
    let mut frame = [0_u8; 56];
    frame[0] = 0x10;
    frame[4..10].copy_from_slice(&LOCAL);
    frame[10..16].copy_from_slice(&BSSID);
    frame[16..22].copy_from_slice(&BSSID);
    frame[28..30].copy_from_slice(&7_u16.to_le_bytes());
    frame[30..].copy_from_slice(&[
        221, 24, 0x00, 0x50, 0xf2, 0x02, 1, 1, 3, 0, 0x03, 0xa4, 0, 0, 0x27, 0xa4, 0, 0, 0x42,
        0x43, 94, 0, 0x62, 0x32, 47, 0,
    ]);

    let response =
        parse_association_response(&frame, Eui48::new(LOCAL), Eui48::new(BSSID)).unwrap();
    let parameters = response.wmm_parameters.unwrap();
    assert_eq!(parameters.parameter_set_count, 3);
    assert_eq!(
        parameters
            .access_category(crate::qos::WmmAccessCategory::Video)
            .txop_limit
            .units(),
        94
    );
    assert_eq!(
        parameters
            .access_category(crate::qos::WmmAccessCategory::Voice)
            .txop_limit
            .units(),
        47
    );
}

#[test]
fn station_encoders_admit_complete_capacity_before_writing() {
    use crate::address::{Bssid, OwnAddress};
    let source = OwnAddress::new(IndividualAddress::new(Eui48::new(LOCAL)).unwrap());
    let bssid = Bssid::new(IndividualAddress::new(Eui48::new(BSSID)).unwrap()).unwrap();
    let sequence_number = seq(0);
    let data = StaOpenDataFrame {
        priority: crate::qos::WmmUserPriority::UP7,
        peer_qos: crate::data::PeerQos::NonQos,
        source,
        bssid,
        destination: Eui48::new(BSSID),
        sequence_number,
        ether_type: EtherType::new(0x888e),
        payload: &[1, 2, 3],
    };
    let protected_data = StaProtectedDataFrame {
        source,
        bssid,
        destination: Eui48::new(BSSID),
        sequence_number,
        user_priority: crate::qos::WmmUserPriority::UP7,
        peer_qos: crate::data::PeerQos::Qos,
        ccmp_header: [0; CCMP_HEADER_LEN],
        ether_type: EtherType::new(0x0800),
        payload: &[1, 2, 3],
    };
    let open = OpenAuthenticationRequest {
        source,
        bssid,
        sequence_number,
    };
    let management = StaManagementFrame {
        source,
        bssid,
        sequence_number,
        subtype: StaManagementSubtype::Action,
        body: &[3, 1, 0],
    };
    let protected_management = StaProtectedManagementFrame {
        source,
        bssid,
        sequence_number,
        subtype: StaManagementSubtype::Action,
        ccmp_header: [0; CCMP_HEADER_LEN],
        body: &[3, 1, 0],
    };
    let sae = SaeAuthenticationFrame {
        source,
        bssid,
        sequence_number,
        transaction: crate::management::AuthenticationTransaction::new(1),
        status_code: crate::status::StatusCode::SUCCESS,
        body: &[1, 2, 3],
    };
    type Encoder<'a> = dyn for<'o> Fn(&'o mut [u8]) -> Result<&'o mut [u8], StationFrameError> + 'a;
    let encoders: [&Encoder<'_>; 6] = [
        &|out| data.encode(out),
        &|out| protected_data.encode(out),
        &|out| open.encode(out),
        &|out| management.encode(out),
        &|out| protected_management.encode(out),
        &|out| sae.encode(out),
    ];
    for encode in encoders {
        let mut complete = [0xa5; 128];
        let required = encode(&mut complete).unwrap().len();
        for capacity in 0..required {
            let mut short = [0xa5; 128];
            assert_eq!(
                encode(&mut short[..capacity]),
                Err(StationFrameError::OutputTooSmall { required })
            );
            assert_eq!(short, [0xa5; 128]);
        }
        assert!(complete[required..].iter().all(|byte| *byte == 0xa5));
    }
}

/// The RSN association of `akm`, with BIP-CMAC-128 when `management`
/// protects management frames.
fn rsn_association(
    akm: AssociationAkm,
    spp: Spp,
    management: crate::security::ManagementProtection,
) -> RsnAssociation {
    RsnAssociation {
        akm,
        spp,
        management: management
            .capable()
            .then_some(crate::security::GroupManagementCipher::BipCmac128),
        pmkid: None,
    }
}

/// SPP A-MSDU capable, then the MFPC and MFPR of `management`.
const fn capabilities(management: crate::security::ManagementProtection) -> u16 {
    0x0400
        | match management {
            crate::security::ManagementProtection::Disabled => 0,
            crate::security::ManagementProtection::Capable => 0x0080,
            crate::security::ManagementProtection::Required => 0x00c0,
        }
}

fn h2e() -> crate::security::rsn::RsnExtendedCapabilities {
    crate::security::rsn::RsnExtendedCapabilities::from_bytes([0; 2])
        .with_sae_h2e(true)
        .with_spp_capable(true)
}

#[test]
fn a_selection_encodes_one_suite_and_the_chosen_capabilities() {
    let selected = SelectedRsn::rsn(
        rsn_association(
            AssociationAkm::Psk,
            Spp::NotNegotiated,
            crate::security::ManagementProtection::Disabled,
        ),
        crate::security::rsn::RsnCapabilities::from_bytes(
            capabilities(crate::security::ManagementProtection::Disabled).to_le_bytes(),
        ),
        None,
        GroupManagementSuite::Omitted,
    );
    let bytes = selected.as_bytes();
    assert_eq!(bytes.len(), SELECTED_RSN_IE_LEN);
    let element = crate::security::rsn::RsnElement::parse(bytes).unwrap();
    assert!(
        element
            .akm_suites()
            .contains(crate::security::rsn::AkmSuite::PSK)
    );
    // SPP A-MSDU capable only.
    assert_eq!(&bytes[20..22], &[0, 4]);
    assert!(!selected.security().protects_management());

    let sae = SelectedRsn::rsn(
        rsn_association(
            AssociationAkm::Sae(SaePwe::HashToElement),
            Spp::Negotiated,
            crate::security::ManagementProtection::Required,
        ),
        crate::security::rsn::RsnCapabilities::from_bytes(
            capabilities(crate::security::ManagementProtection::Required).to_le_bytes(),
        ),
        Some(h2e()),
        GroupManagementSuite::Omitted,
    );
    // MFPC, MFPR and SPP A-MSDU capable, then the RSNXE announcing H2E and SPP.
    assert_eq!(&sae.as_bytes()[20..22], &[0xc0, 4]);
    assert_eq!(&sae.as_bytes()[22..], &[244, 2, 0x21, 0x40]);
    let AssociationSecurity::Rsn(association) = sae.security() else {
        panic!("an RSN association");
    };
    assert_eq!(association.spp, Spp::Negotiated);
    assert!(sae.security().protects_management());
    assert!(SelectedRsn::OPEN.as_bytes().is_empty());
}

#[test]
fn a_resumed_sae_selection_lists_its_pmkid_before_the_rsnxe_once() {
    let selected = SelectedRsn::rsn(
        rsn_association(
            AssociationAkm::Sae(SaePwe::HuntingAndPecking),
            Spp::Negotiated,
            crate::security::ManagementProtection::Required,
        ),
        crate::security::rsn::RsnCapabilities::from_bytes(
            capabilities(crate::security::ManagementProtection::Required).to_le_bytes(),
        ),
        Some(h2e()),
        GroupManagementSuite::Omitted,
    );
    let resumed = selected.with_pmkid(Pmkid::from_octets([0x5a; 16])).unwrap();
    let bytes = resumed.as_bytes();
    // No cipher is named.
    assert_eq!(bytes.len(), SELECTED_SECURITY_IES_CAPACITY - 4);
    assert_eq!(&bytes[..2], &[48, 38]);
    assert_eq!(&bytes[2..22], &selected.as_bytes()[2..22]);
    assert_eq!(&bytes[22..24], &[1, 0]);
    assert_eq!(&bytes[24..40], &[0x5a; 16]);
    assert_eq!(&bytes[40..], &[244, 2, 0x21, 0x40]);
    // A second PMKID and a non-SAE selection are refused.
    assert_eq!(resumed.with_pmkid(Pmkid::from_octets([0xa5; 16])), None);
    assert_eq!(
        SelectedRsn::rsn(
            rsn_association(
                AssociationAkm::Psk,
                Spp::Negotiated,
                crate::security::ManagementProtection::Disabled
            ),
            crate::security::rsn::RsnCapabilities::from_bytes(
                capabilities(crate::security::ManagementProtection::Disabled).to_le_bytes()
            ),
            None,
            GroupManagementSuite::Omitted
        )
        .with_pmkid(Pmkid::from_octets([0x5a; 16])),
        None
    );
}

/// A named group management cipher stands behind an empty PMKID list, and behind the PMKID of a
/// resumed association; an association without one names none.
#[test]
fn a_selection_names_the_group_management_cipher_behind_its_pmkids() {
    use crate::security::rsn::{CipherSuite, RsnElement};
    let selected = |protection| {
        SelectedRsn::rsn(
            rsn_association(
                AssociationAkm::Sae(SaePwe::HashToElement),
                Spp::Negotiated,
                protection,
            ),
            crate::security::rsn::RsnCapabilities::from_bytes(
                capabilities(protection).to_le_bytes(),
            ),
            Some(h2e()),
            GroupManagementSuite::Named,
        )
    };
    let named = selected(crate::security::ManagementProtection::Required);
    let resumed = named.with_pmkid(Pmkid::from_octets([0x5a; 16])).unwrap();
    for (selected, pmkids) in [(named, &[][..]), (resumed, &[0x5a; 16])] {
        let bytes = selected.as_bytes();
        let element = &bytes[..usize::from(bytes[1]) + 2];
        let count = [u8::from(!pmkids.is_empty()), 0];
        let expected = [&count[..], pmkids, &[0, 0x0f, 0xac, 6]].concat();
        assert_eq!(element[22..], expected);
        assert_eq!(bytes[element.len()..], [244, 2, 0x21, 0x40]);
        let parsed = RsnElement::parse(element).unwrap();
        assert_eq!(
            parsed.group_management_cipher(),
            Some(CipherSuite::BIP_CMAC_128)
        );
    }
    assert_eq!(resumed.as_bytes().len(), SELECTED_SECURITY_IES_CAPACITY);
    let without = selected(crate::security::ManagementProtection::Disabled);
    assert_eq!(without.as_bytes().len(), SELECTED_RSN_IE_LEN + 4);
}

#[test]
fn an_open_qos_data_frame_carries_its_tid_and_decodes_back() {
    let source = crate::address::OwnAddress::new(
        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
    );
    let bssid = crate::address::Bssid::new(
        oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
    )
    .unwrap();
    let frame = StaOpenDataFrame {
        source,
        bssid,
        destination: Eui48::new([0x30; 6]),
        sequence_number: seq(0x12),
        priority: crate::qos::WmmUserPriority::UP5,
        peer_qos: crate::data::PeerQos::Qos,
        ether_type: EtherType::new(0x0800),
        payload: &[1, 2, 3],
    };
    let mut output = [0_u8; 64];
    let len = frame.encode(&mut output).unwrap().len();
    assert_eq!(len, 26 + 8 + 3);
    assert_eq!(&output[..2], &[0x88, 0x01]);
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[10..16], &LOCAL);
    assert_eq!(&output[16..22], &[0x30; 6]);
    assert_eq!(&output[22..24], &0x0120_u16.to_le_bytes());
    assert_eq!(&output[24..26], &[5, 0]);
    assert_eq!(
        &output[26..len],
        &[0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x00, 1, 2, 3]
    );
    let header = crate::frame::MacHeader::decode(&output[..len]).unwrap();
    assert_eq!(header.qos().map(|qos| qos.tid().get()), Some(5));

    // Without QoS the same MSDU is a plain data frame; a short output is
    // refused.
    let plain = StaOpenDataFrame {
        peer_qos: crate::data::PeerQos::NonQos,
        ..frame
    };
    let len = plain.encode(&mut output).unwrap().len();
    assert_eq!(len, 24 + 8 + 3);
    assert_eq!(&output[..2], &[0x08, 0x01]);
    assert_eq!(
        plain.encode(&mut [0; 30]),
        Err(StationFrameError::OutputTooSmall { required: 35 })
    );
}

#[test]
fn wmm_is_accepted_by_a_wmm_element_ht_or_he_alone() {
    use crate::scan::ElementPresence::{Absent, Present};
    let ht = crate::ht::ht_peer_capabilities(&{
        let mut element = [0; 28];
        element[..6].copy_from_slice(&[45, 26, 0, 0, 0, 0xff]);
        element
    });
    let response = |ht, wmm_element, he| AssociationResponse {
        capability_info: crate::management::CapabilityInformation::from_bytes([0; 2]),
        status_code: crate::status::StatusCode::SUCCESS,
        association_id: crate::management::AidField::from_bytes([1, 0xc0]),
        ht_peer: ht,
        ht_operation: HtOperationSaid::Nothing,
        class: OperatingClassSaid::Nothing,
        he,
        wmm_element,
        wmm_parameters: None,
        association_comeback: None,
    };
    let he = ResponseHeElements::new(&[255, 4, 35, 0, 0, 0], &[]).unwrap();
    assert!(!response(None, Absent, ResponseHeElements::NONE).wmm());
    assert!(response(None, Present, ResponseHeElements::NONE).wmm());
    assert!(response(ht, Absent, ResponseHeElements::NONE).wmm());
    assert!(response(None, Absent, he).wmm());
}

/// A response matches the security selected from the scan by its Privacy
/// bit alone: set for CCMP, clear for Open.
#[test]
fn a_response_matches_its_security_by_privacy() {
    use crate::scan::ElementPresence::Absent;
    let response = |privacy| AssociationResponse {
        capability_info: crate::management::CapabilityInformation::from_bytes([0; 2])
            .with_privacy(privacy),
        status_code: crate::status::StatusCode::SUCCESS,
        association_id: crate::management::AidField::from_bytes([1, 0xc0]),
        ht_peer: None,
        ht_operation: HtOperationSaid::Nothing,
        class: OperatingClassSaid::Nothing,
        he: ResponseHeElements::NONE,
        wmm_element: Absent,
        wmm_parameters: None,
        association_comeback: None,
    };
    assert!(response(true).matches_security(LinkProtection::Ccmp));
    assert!(!response(true).matches_security(LinkProtection::Open));
    assert!(response(false).matches_security(LinkProtection::Open));
    assert!(!response(false).matches_security(LinkProtection::Ccmp));
}

/// The operating classes of a station of both bands, on channel 6.
fn of_every_class() -> crate::channel_switch::SupportedOperatingClasses {
    use crate::channel::{Band, Channel, ChannelWidth};
    let widths = [
        ChannelWidth::Mhz20,
        ChannelWidth::Mhz40Above,
        ChannelWidth::Mhz40Below,
    ];
    let every = [Band::Ghz2_4, Band::Ghz5].into_iter().flat_map(|band| {
        (0..=u8::MAX).flat_map(move |number| {
            widths
                .into_iter()
                .filter_map(move |width| Channel::new(band, number, width).ok())
        })
    });
    let channel = Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap();
    crate::channel_switch::SupportedOperatingClasses::new(channel, every)
}

/// Every request says that its station follows an extended channel switch and which operating classes
/// it has: a non-HT one, an HT one before its WMM element, and an HE one in its own element, whose other
/// bits stay.
#[test]
fn every_association_request_says_that_it_follows_an_extended_switch() {
    use crate::power::Dbm;
    let mut record = crate::scan::ScanRecord::new(
        crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        crate::tsf::BeaconInterval::new(crate::tsf::TimeUnits::new(100)).unwrap(),
    );
    record.set_supported_rates(&[0x82]).unwrap();
    let mut ht = [0; 28];
    ht[..2].copy_from_slice(&[45, 26]);
    let mut he = [0; 24];
    he[..3].copy_from_slice(&[255, 22, 35]);
    let wmm = [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0];
    let mut says = [0; 14];
    says[..5].copy_from_slice(&[127, 12, 0x80, 0, 0x08]);
    let mut elements = AssociationCapabilities {
        ht: HtCapabilityElements {
            mhz20: ht,
            mhz40: ht,
        },
        ht_with_he: ht,
        he,
        he_extended: Some(says),
        wmm,
    };
    let with_he = AssociationPhyElements::He {
        ht_capability: &ht,
        he_capability: &he,
        power_capability: StaPowerCapability::new(Dbm::new(0), Dbm::new(20)).unwrap(),
        he_ul_mu_power: HeUlMuPowerCapability::from_rate_power_indices([0; 10]).unwrap(),
    };
    let carried = |phy, elements: &AssociationCapabilities| {
        let mut output = [0; ASSOCIATION_REQUEST_CAPACITY];
        let frame = AssociationRequest {
            source: crate::address::OwnAddress::new(
                oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
            ),
            access_point: &record,
            sequence_number: seq(2),
            listen_interval: crate::management::ListenInterval::new(10),
            phy,
            operates: of_every_class(),
            security: &SelectedRsn::OPEN,
        }
        .encode(&mut output, elements)
        .unwrap();
        let mut carried = std::vec::Vec::new();
        let mut rest = &frame[28..];
        while let [id, length, ..] = *rest {
            let (element, behind) = rest.split_at(2 + usize::from(length));
            carried.push((id, element[2..].to_vec()));
            rest = behind;
        }
        carried
    };
    let ids = |carried: &[(u8, std::vec::Vec<u8>)]| {
        let ids = carried.iter().map(|(id, _)| *id);
        ids.collect::<std::vec::Vec<_>>()
    };
    let non_ht = carried(AssociationPhyElements::NonHt, &elements);
    assert_eq!(ids(&non_ht), [0, 1, 59, 127]);
    assert_eq!(non_ht[3].1, [0x04]);
    let ht = AssociationPhyElements::Ht { ht_capability: &ht };
    let ht = carried(ht, &elements);
    assert_eq!(ids(&ht), [0, 1, 59, 45, 127, 221]);
    assert_eq!(ht[4].1, [0x04]);
    let he = carried(with_he, &elements);
    assert_eq!(ids(&he), [0, 1, 33, 59, 45, 255, 255, 221, 127]);
    assert_eq!(he[8].1, [0x84, 0, 0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    elements.he_extended = None;
    assert_eq!(carried(with_he, &elements)[8].1, [0x04]);
}

/// An Open, non-HT Association Request: its header, Capability Information
/// and Listen Interval at their places, and the length it wrote.
#[test]
fn an_association_request_writes_its_fixed_fields_and_its_length() {
    // A beacon of BSSID: no SSID, one supported rate, 1 Mb/s basic.
    let mut beacon = std::vec![0_u8; 24];
    beacon[..2].copy_from_slice(&[0x80, 0x00]);
    beacon[4..10].copy_from_slice(&[0xff; 6]);
    beacon[10..16].copy_from_slice(&BSSID);
    beacon[16..22].copy_from_slice(&BSSID);
    beacon.extend_from_slice(&[0; 8]);
    beacon.extend_from_slice(&[100, 0, 0x01, 0x00]);
    beacon.extend_from_slice(&[0, 0, 1, 1, 0x82]);
    let record = crate::scan::parse_management(&beacon, crate::channel::Band::Ghz2_4).unwrap();
    let capabilities = AssociationCapabilities {
        ht: HtCapabilityElements {
            mhz20: [0; 28],
            mhz40: [0; 28],
        },
        ht_with_he: [0; 28],
        he: [0; 24],
        he_extended: None,
        wmm: [0; 9],
    };
    let mut output = [0xa5_u8; 128];
    let length = AssociationRequest {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        access_point: &record,
        sequence_number: seq(2),
        listen_interval: crate::management::ListenInterval::new(10),
        phy: AssociationPhyElements::NonHt,
        operates: of_every_class(),
        security: &SelectedRsn::OPEN,
    }
    .encode(&mut output, &capabilities)
    .unwrap()
    .len();
    assert!(length > 28, "{length}");
    assert_eq!(&output[..2], &[0x00, 0x00], "Association Request");
    assert_eq!(&output[4..10], &BSSID);
    assert_eq!(&output[10..16], &LOCAL);
    // ESS, and Privacy clear for Open.
    assert_eq!(output[24] & 0x11, 0x01);
    assert_eq!(&output[26..28], &[10, 0]);
    assert!(output[length..].iter().all(|octet| *octet == 0xa5));
    assert_eq!(&output[length - 3..length], &[127, 1, 0x04]);
}

/// The longest request there is, of each element at its longest, is as long as its capacity says, and
/// one octet less has no room for it.
#[test]
fn the_longest_association_request_has_its_capacity() {
    use crate::power::Dbm;
    let mut record = crate::scan::ScanRecord::new(
        crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(BSSID)).unwrap(),
        )
        .unwrap(),
        crate::tsf::BeaconInterval::new(crate::tsf::TimeUnits::new(100)).unwrap(),
    );
    record.set_ssid(&[b'a'; 32]).unwrap();
    record.set_supported_rates(&[0x82; 8]).unwrap();
    record.set_extended_supported_rates(&[0x0c; 16]).unwrap();
    let protection = crate::security::ManagementProtection::Required;
    let security = SelectedRsn::rsn(
        rsn_association(
            AssociationAkm::Sae(SaePwe::HashToElement),
            Spp::Negotiated,
            protection,
        ),
        crate::security::rsn::RsnCapabilities::from_bytes(capabilities(protection).to_le_bytes()),
        Some(h2e()),
        GroupManagementSuite::Named,
    )
    .with_pmkid(Pmkid::from_octets([0x5a; 16]))
    .unwrap();
    let elements = AssociationCapabilities {
        ht: HtCapabilityElements {
            mhz20: [0; 28],
            mhz40: [0; 28],
        },
        ht_with_he: [0; 28],
        he: [0; 24],
        he_extended: Some([0; 14]),
        wmm: [0; 9],
    };
    let request = AssociationRequest {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(LOCAL)).unwrap(),
        ),
        access_point: &record,
        sequence_number: seq(2),
        listen_interval: crate::management::ListenInterval::new(10),
        phy: AssociationPhyElements::He {
            ht_capability: &elements.ht_with_he,
            he_capability: &elements.he,
            power_capability: StaPowerCapability::new(Dbm::new(0), Dbm::new(20)).unwrap(),
            he_ul_mu_power: HeUlMuPowerCapability::from_rate_power_indices([0; 10]).unwrap(),
        },
        operates: of_every_class(),
        security: &security,
    };
    let mut output = [0; ASSOCIATION_REQUEST_CAPACITY];
    let length = request.encode(&mut output, &elements).unwrap().len();
    assert_eq!(length, ASSOCIATION_REQUEST_CAPACITY);
    let short = &mut output[..ASSOCIATION_REQUEST_CAPACITY - 1];
    assert!(request.encode(short, &elements).is_err());
}
