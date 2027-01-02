use crate::ap::profile::tests::TEST_ADVERTISEMENT;
use crate::management::DialogToken;
use crate::qos::Tid;

const TEST_HT_CAPABILITIES: crate::ht::HtLocalCapabilities = crate::ht::HtLocalCapabilities::new(
    crate::ht::HtCapabilityInfo::from_bytes([0x6c, 0x10]),
    crate::ht::HtAmpduParameters::from_bytes([0x03]),
);

use super::*;
use crate::protection::ApBssProtection;
use crate::sequence::seq;

/// The individual address `octets`.
fn individual(octets: [u8; 6]) -> IndividualAddress {
    IndividualAddress::new(Eui48::new(octets)).unwrap()
}

/// `answer` to an association on the 20 MHz channel 6 of a protected BSS.
fn response(answer: ApAssociationAnswer) -> ApAssociationResponse<'static> {
    ApAssociationResponse {
        he: None,
        advertisement: &TEST_ADVERTISEMENT,
        access_point: Eui48::new([2, 0, 0, 0, 0, 1]),
        peer: Eui48::new([2, 0, 0, 0, 0, 2]),
        asked: asked(ApAssociationKind::Association),
        answer,
        sequence: seq(8),
        channel: Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz20).unwrap(),
        country: &crate::country::tests::TEST_COUNTRY,
        peer_ht: None,
        security: LinkProtection::Ccmp,
        elements: crate::security::BssSecurityElements::OPEN,
        protection: ApBssProtection::default(),
    }
}

/// A request of `kind` with WMM's element.
fn asked(kind: ApAssociationKind) -> ApAssociationAsked {
    ApAssociationAsked {
        kind,
        wmm: WmmInformation::Present,
    }
}

/// The octets of the classes' element of a network that can be in one.
const CLASSES: usize = 4;
/// Those of the Extended Capabilities.
const EXTENDED: usize = 3;

/// The body of `response`: what follows its header.
fn body(response: &ApAssociationResponse<'_>) -> std::vec::Vec<u8> {
    let mut frame = [0; AP_ASSOCIATION_RESPONSE_LEN];
    let length = response.write(&mut frame);
    length.prefix(&frame)[MANAGEMENT_HEADER_LEN..].to_vec()
}

/// The elements of the response's `body`, each whole.
fn elements(body: &[u8]) -> std::vec::Vec<&[u8]> {
    // The Capability Information, the Status Code and the AID go before.
    let mut rest = &body[6..];
    let mut elements = std::vec::Vec::new();
    while !rest.is_empty() {
        let (element, after) = rest.split_at(2 + usize::from(rest[1]));
        elements.push(element);
        rest = after;
    }
    elements
}

/// The elements go in the order of their frame's table (IEEE Std
/// 802.11-2024, Tables 9-65 and 9-67), a refusal's Timeout Interval after
/// the Extended Supported Rates and before the HT elements, the vendor's own
/// last; the ERP element, in neither table, after the Extended Supported
/// Rates.
#[test]
fn the_elements_go_in_the_order_of_their_frames_table() {
    let accepted = ApAssociationAnswer::Accepted(AssociationId::new(1).unwrap());
    let refused =
        ApAssociationAnswer::Refused(ApAssociationRefusal::Status(StatusCode::DENIED_RATES));
    let later = ApAssociationAnswer::Refused(ApAssociationRefusal::ComeBack(
        crate::tsf::ComebackTime::new(1_000),
    ));
    let ghz2_4 = Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz20).unwrap();
    let ghz5 = Channel::ghz5(36, crate::channel::ChannelWidth::Mhz20).unwrap();
    let open = crate::security::BssSecurityElements::OPEN;
    let sae = crate::security::test_elements::WPA3_PERSONAL;
    // The rates, the ERP, the Timeout Interval, the HT Capabilities and
    // Operation, the RSNXE of a BSS that advertises one, WMM.
    for (answer, channel, elements_of, order) in [
        (
            accepted,
            ghz2_4,
            open,
            &[1, 50, 42, 59, 45, 61, 127, 221][..],
        ),
        (refused, ghz2_4, open, &[1, 50, 42, 59, 45, 61, 127, 221]),
        (later, ghz2_4, open, &[1, 50, 42, 56, 59, 45, 61, 127, 221]),
        (later, ghz5, open, &[1, 50, 56, 59, 45, 61, 127, 221]),
        (
            accepted,
            ghz2_4,
            sae,
            &[1, 50, 42, 59, 45, 61, 127, 244, 221],
        ),
        (
            later,
            ghz2_4,
            sae,
            &[1, 50, 42, 56, 59, 45, 61, 127, 244, 221],
        ),
    ] {
        for kind in [
            ApAssociationKind::Association,
            ApAssociationKind::Reassociation,
        ] {
            let body = body(&ApAssociationResponse {
                asked: asked(kind),
                channel,
                elements: elements_of,
                ..response(answer)
            });
            let ids: std::vec::Vec<u8> = elements(&body).iter().map(|e| e[0]).collect();
            assert_eq!(ids, order);
            // The very element that the beacon has.
            let rsnxe = elements(&body)
                .into_iter()
                .find(|element| element[0] == 244);
            assert_eq!(rsnxe.unwrap_or(&[]), elements_of.rsnxe());
        }
    }
}

/// The access point tells WMM's parameters to who asked with WMM's element,
/// accepted or refused, and to nobody else; the rest is the same.
#[test]
fn wmms_parameters_answer_wmms_element_alone() {
    for answer in [
        ApAssociationAnswer::Accepted(AssociationId::new(1).unwrap()),
        ApAssociationAnswer::Refused(ApAssociationRefusal::Status(StatusCode::DENIED_RATES)),
    ] {
        for kind in [
            ApAssociationKind::Association,
            ApAssociationKind::Reassociation,
        ] {
            let with = body(&ApAssociationResponse {
                asked: asked(kind),
                ..response(answer)
            });
            let without = body(&ApAssociationResponse {
                asked: ApAssociationAsked {
                    kind,
                    wmm: WmmInformation::Absent,
                },
                ..response(answer)
            });
            let element = TEST_ADVERTISEMENT.wmm.element();
            assert_eq!(with, [&without[..], &element].concat());
            assert!(elements(&without).iter().all(|element| element[0] != 221));
        }
    }
}

/// The refusal for now is the longest response without HE, and a station reads its
/// time.
#[test]
fn a_refusal_for_now_names_its_comeback_time() {
    use crate::tsf::ComebackTime;
    let time = ComebackTime::new(1_000);
    let longest = crate::security::BssSecurityElements::new(&[], &[244, 3, 0x22, 0, 0x20]).unwrap();
    let mut frame = [0; AP_ASSOCIATION_RESPONSE_LEN];
    let length = ApAssociationResponse {
        elements: longest,
        ..response(ApAssociationAnswer::Refused(
            ApAssociationRefusal::ComeBack(time),
        ))
    }
    .write(&mut frame);
    // Its network can be in one class, and the capacity has the most; nobody is refused with HE.
    let longest = AP_ASSOCIATION_RESPONSE_LEN - SupportedOperatingClasses::CAPACITY + CLASSES
        - HE_NETWORK_ELEMENTS_LEN;
    assert_eq!(length.get(), longest);
    let read = crate::station::association::parse_association_response(
        &frame,
        Eui48::new([2, 0, 0, 0, 0, 2]),
        Eui48::new([2, 0, 0, 0, 0, 1]),
    )
    .unwrap();
    assert_eq!(read.status_code, StatusCode::REFUSED_TEMPORARILY);
    assert_eq!(read.association_comeback, Some(time));
}

#[test]
fn association_response_owns_status_aid_and_ht_channel_capability() {
    let refused = body(&response(ApAssociationAnswer::Refused(
        ApAssociationRefusal::Status(StatusCode::DENIED_NO_MORE_STAS),
    )));
    assert_eq!(&refused[2..4], &17_u16.to_le_bytes());
    assert_eq!(&refused[4..6], &[0, 0]);
    let accepted = response(ApAssociationAnswer::Accepted(
        AssociationId::new(1).unwrap(),
    ));
    let ht20 = body(&accepted);
    assert_eq!(
        ht20.len(),
        AP_ASSOCIATION_RESPONSE_BODY_LEN + CLASSES + EXTENDED
    );
    assert_eq!(&ht20[4..6], &0xc001_u16.to_le_bytes());
    assert!(ht20.windows(2).any(|window| window == [45, 26]));
    assert!(ht20.windows(3).any(|window| window == [61, 22, 6]));

    let mut peer_ht_record = crate::ht::ht_capability_ie(TEST_HT_CAPABILITIES, accepted.channel);
    peer_ht_record[4] = 0x17;
    let peer = body(&ApAssociationResponse {
        peer_ht: ht_peer_capabilities(&peer_ht_record),
        ..accepted
    });
    let capability = |body: &[u8]| {
        let elements = elements(body);
        let found = elements.iter().find(|element| element[0] == 45);
        found.unwrap().to_vec()
    };
    assert_eq!(
        capability(&peer)[4],
        0x17,
        "association response must carry the vendor-negotiated peer spacing"
    );

    let ht40 = body(&ApAssociationResponse {
        channel: Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz40Below).unwrap(),
        ..accepted
    });
    // The class is that of the channel, of those that the network can be in.
    assert!(elements(&ht20).contains(&&[59, 2, 81, 81][..]));
    assert!(elements(&ht40).contains(&&[59, 2, 84, 81][..]));
    assert!(ht40.windows(4).any(|window| window == [45, 26, 0x6e, 0x10]));
    assert!(ht40.windows(4).any(|window| window == [61, 22, 6, 0x07]));
    let ht40 = capability(&ht40);
    assert_eq!(
        ht40[crate::ht::HtDuplicateMcs32::CAPABILITY_IE_BYTE]
            & crate::ht::HtDuplicateMcs32::CAPABILITY_IE_MASK,
        0,
        "the AP response must not advertise unqualified local MCS32 reception"
    );
    assert_eq!(
        ht40[17], 0x01,
        "the AP response must keep the implemented TX/RX MCS0..MCS7 sets equal"
    );
}

#[test]
fn a_5_ghz_association_response_carries_no_erp_element() {
    let accepted = response(ApAssociationAnswer::Accepted(
        AssociationId::new(1).unwrap(),
    ));
    let ghz5 = body(&ApAssociationResponse {
        channel: Channel::ghz5(36, crate::channel::ChannelWidth::Mhz20).unwrap(),
        ..accepted
    });
    assert_eq!(
        ghz5.len(),
        AP_ASSOCIATION_RESPONSE_BODY_LEN + CLASSES + EXTENDED - 3
    );
    assert!(elements(&ghz5).iter().all(|element| element[0] != 42));
    assert!(ghz5.windows(3).any(|window| window == [61, 22, 36]));
}

/// The rates of a Supported Rates element that are no legacy rate, or not
/// the access point's, are not shared.
#[test]
fn the_shared_rates_are_those_that_both_have() {
    use SharedRate::{Cck5M5, Cck11M, Dsss1M, Dsss2M, Ofdm6M, Ofdm9M, Ofdm54M};
    for (elements, expected) in [
        (&[][..], &[][..]),
        (&[1, 2, 0x7f, 0x03], &[]),
        (&[1, 1, 0x82], &[Dsss1M]),
        (&[1, 3, 0x84, 0x82, 0x84], &[Dsss1M, Dsss2M]),
        (&[1, 4, 11, 22, 12, 18], &[Cck5M5, Cck11M, Ofdm6M, Ofdm9M]),
        // Both elements', in either order.
        (&[1, 1, 0x82, 50, 1, 108], &[Dsss1M, Ofdm54M]),
        (&[50, 1, 108, 1, 1, 0x82], &[Dsss1M, Ofdm54M]),
    ] {
        assert_eq!(
            shared_legacy_rates(&TEST_ADVERTISEMENT, elements),
            oer_portable_values_bounded::Set::of_each(expected.iter().copied()),
            "{elements:?}"
        );
    }
}

#[test]
fn an_access_points_eapol_is_from_the_ds_and_of_its_clients_qos() {
    use crate::data::PeerQos;
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    use FrameProtection::{Protected, Unprotected};
    for (qos, control, tid, protection, second, ccmp) in [
        (PeerQos::NonQos, 0x08, &[][..], Unprotected, 0x02, &[][..]),
        (PeerQos::Qos, 0x88, &[7, 0], Unprotected, 0x02, &[]),
        // Under the client's key: room for a packet number, which its publication gives.
        (PeerQos::Qos, 0x88, &[7, 0], Protected, 0x42, &[0; 8]),
    ] {
        let mut output = [0; 64];
        let length = ApDataFrame {
            access_point: Eui48::new(access_point),
            destination: Eui48::new(peer),
            sequence_number: seq(9),
            priority: crate::qos::WmmUserPriority::UP7,
            qos,
            protection,
            ether_type: EtherType::new(0x888e),
            payload: (&[1, 2, 3, 0xee], Length::constant::<3>()),
        }
        .encode(&mut output);
        let expected = [
            &[control, second, 0, 0][..],
            &peer,
            &access_point,
            &access_point,
            &[0x90, 0],
            tid,
            ccmp,
            &[0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e, 1, 2, 3],
        ]
        .concat();
        assert_eq!(length.prefix(&output), expected);
        assert_eq!(output[length.get()], 0, "nothing past the payload's length");
    }
}

#[test]
fn ap_action_frame_and_parser_preserve_per_peer_addba_identity() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let body = [3, 1, 7, 0, 0, 0x02, 0x08, 0, 0];
    let mut frame = [0_u8; 33];
    frame[0] = 0xd0;
    frame[16..22].copy_from_slice(&access_point);
    frame[22..24].copy_from_slice(&0x0090_u16.to_le_bytes());
    frame[24..].copy_from_slice(&body);
    frame[4..10].copy_from_slice(&access_point);
    frame[10..16].copy_from_slice(&peer);
    assert!(matches!(
        parse_ap_management_request(&TEST_ADVERTISEMENT, &frame, Eui48::new(access_point)),
        Some(ApManagementRequest::BlockAck {
            peer: parsed_peer,
            action: BlockAckAction::AddbaResponse {
                dialog_token,
                parameters,
                ..
            },
        }) if dialog_token == DialogToken::new(7) && parsed_peer == individual(peer) && (parameters.tid(), parameters.buffer_size()) == (Tid::constant::<0>(), crate::block_ack::frame::BufferSize::Window(crate::block_ack::frame::BlockAckWindow::constant::<32>()))
    ));
}

/// The +HTC bit of a management frame says that an HT Control field lies behind its header.
#[test]
fn an_ht_control_field_is_no_part_of_the_body() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut frame = std::vec![0xc0, 0x80, 0, 0];
    for address in [access_point, peer, access_point] {
        frame.extend(address);
    }
    frame.extend([0x90, 0]);
    // The field, and reason 8 behind it.
    frame.extend([3, 0, 0, 0, 8, 0]);
    let parsed = parse_ap_management_request(&TEST_ADVERTISEMENT, &frame, Eui48::new(access_point));
    assert!(
        matches!(
            parsed,
            Some(ApManagementRequest::Deauthentication { reason, .. }) if reason == ReasonCode::new(8)
        ),
        "{parsed:?}"
    );
    frame.truncate(26);
    let cut = parse_ap_management_request(&TEST_ADVERTISEMENT, &frame, Eui48::new(access_point));
    assert!(cut.is_none(), "its field is cut");
}

#[test]
fn peer_disconnect_frames_own_subtype_reason_and_sequence() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut output = [0; AP_PEER_DISCONNECT_LEN];
    assert_eq!(
        write_ap_peer_disconnect(
            &mut output,
            Eui48::new(access_point),
            Eui48::new(peer),
            ApPeerDisconnectKind::Disassociation,
            crate::status::ReasonCode::new(4),
            seq(7),
        )
        .get(),
        AP_PEER_DISCONNECT_LEN,
    );
    assert_eq!(&output[..2], &0x00a0_u16.to_le_bytes());
    assert_eq!(&output[4..10], &peer);
    assert_eq!(&output[10..16], &access_point);
    assert_eq!(&output[22..24], &0x0070_u16.to_le_bytes());
    assert_eq!(&output[24..26], &4_u16.to_le_bytes());

    write_ap_peer_disconnect(
        &mut output,
        Eui48::new(access_point),
        Eui48::new(peer),
        ApPeerDisconnectKind::Deauthentication,
        crate::status::ReasonCode::new(2),
        seq(8),
    );
    assert_eq!(&output[..2], &0x00c0_u16.to_le_bytes());
    assert_eq!(&output[24..26], &2_u16.to_le_bytes());
}

/// A PS-Poll says who asks whom, and by which identifier.
#[test]
fn a_ps_poll_names_its_client_and_its_access_point() {
    let mut frame = [0_u8; 16];
    frame[..4].copy_from_slice(&[0xa4, 0x00, 0x23, 0xc1]);
    frame[4..10].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[10..].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    let poll = PsPoll {
        association: AssociationId::new(0x123).unwrap(),
        receiver: Eui48::new([2, 0, 0, 0, 0, 1]),
        transmitter: Eui48::new([1, 2, 3, 4, 5, 6]),
    };
    assert_eq!(PsPoll::parse(&frame), Some(poll));
    assert_eq!(PsPoll::parse(&frame[..15]), None);
    // A BlockAckReq, a data frame, another version.
    for control in [0x84, 0x08, 0xa5] {
        frame[0] = control;
        assert_eq!(PsPoll::parse(&frame), None, "{control:02x}");
    }
}

#[test]
fn sae_authentication_frames_cross_between_station_and_access_point() {
    use crate::station::{SaeAuthenticationFrame, parse_sae_authentication};

    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let commit = [0x13, 0, 0xaa, 0xbb];
    let mut request = [0_u8; 64];
    let len = SaeAuthenticationFrame {
        source: crate::address::OwnAddress::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(peer)).unwrap(),
        ),
        bssid: crate::address::Bssid::new(
            oer_protocols_ieee802_wire::IndividualAddress::new(Eui48::new(access_point)).unwrap(),
        )
        .unwrap(),
        sequence_number: seq(1),
        transaction: crate::management::AuthenticationTransaction::new(1),
        status_code: crate::status::StatusCode::SAE_HASH_TO_ELEMENT,
        body: &commit,
    }
    .encode(&mut request)
    .unwrap()
    .len();
    assert_eq!(
        parse_ap_management_request(
            &TEST_ADVERTISEMENT,
            &request[..len],
            Eui48::new(access_point)
        ),
        Some(ApManagementRequest::SaeAuthentication {
            peer: individual(peer),
            transaction: crate::management::AuthenticationTransaction::new(1),
            status: crate::status::StatusCode::SAE_HASH_TO_ELEMENT,
            body: &commit,
        })
    );

    let confirm = [1, 0, 0xcc];
    let mut response = [0_u8; 64];
    let len = write_sae_authentication(
        &mut response,
        Eui48::new(access_point),
        Eui48::new(peer),
        crate::management::AuthenticationTransaction::new(2),
        crate::status::StatusCode::SUCCESS,
        (&confirm, Length::constant::<3>()),
        seq(2),
    )
    .get();
    let parsed =
        parse_sae_authentication(&response[..len], Eui48::new(peer), Eui48::new(access_point))
            .unwrap();
    assert_eq!(
        parsed.transaction,
        crate::management::AuthenticationTransaction::new(2)
    );
    assert_eq!(parsed.status_code, crate::status::StatusCode::SUCCESS);
    assert_eq!(parsed.body, confirm);
}

#[test]
fn parses_only_requests_for_the_owned_bssid() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut authentication = [0_u8; 30];
    authentication[..2].copy_from_slice(&0x00b0_u16.to_le_bytes());
    authentication[4..10].copy_from_slice(&access_point);
    authentication[10..16].copy_from_slice(&peer);
    authentication[16..22].copy_from_slice(&access_point);
    authentication[26..28].copy_from_slice(&1_u16.to_le_bytes());
    assert_eq!(
        parse_ap_management_request(
            &TEST_ADVERTISEMENT,
            &authentication,
            Eui48::new(access_point)
        ),
        Some(ApManagementRequest::OpenAuthentication {
            peer: individual(peer)
        })
    );
    authentication[4] ^= 1;
    assert_eq!(
        parse_ap_management_request(
            &TEST_ADVERTISEMENT,
            &authentication,
            Eui48::new(access_point)
        ),
        None
    );
}

/// The set of the rate fields `octets`.
fn rates(octets: &[u8]) -> oer_portable_values_bounded::Set<SharedRate> {
    of_rate_elements(octets, &[], RateSelection::All)
}

#[test]
fn association_retains_the_common_advertised_legacy_rates() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut association = [0_u8; 42];
    association[4..10].copy_from_slice(&access_point);
    association[10..16].copy_from_slice(&peer);
    association[16..22].copy_from_slice(&access_point);
    association[28..34].copy_from_slice(&[1, 4, 0x82, 0x84, 0x0c, 0x30]);
    association[34..39].copy_from_slice(&[50, 3, 0x48, 0x6c, 0x7f]);
    association[39..42].copy_from_slice(&[48, 1, 0]);
    assert_eq!(
        parse_ap_management_request(&TEST_ADVERTISEMENT, &association, Eui48::new(access_point)),
        Some(ApManagementRequest::Association {
            peer: individual(peer),
            asked: ApAssociationAsked {
                kind: ApAssociationKind::Association,
                wmm: WmmInformation::Absent,
            },
            listens: crate::management::ListenInterval::new(u16::from_le_bytes([
                association[26],
                association[27],
            ])),
            security: ApAssociationSecurityObservation {
                capability: crate::management::CapabilityInformation::from_bytes([
                    association[24],
                    association[25],
                ]),
                rsn_ie: crate::scan::ElementOccurrence::Once(&association[39..42]),
                rsnxe: crate::scan::ElementOccurrence::Absent,
                rsn_selection: crate::scan::ElementOccurrence::Absent,
                legacy_wpa: crate::scan::ElementPresence::Absent,
                information_elements: crate::scan::ElementList::Complete,
            },
            legacy_rates: rates(&[0x02, 0x04, 0x0c, 0x30, 0x48, 0x6c]),
            ht_capabilities: None,
            he_capabilities: None,
            preamble: crate::phy::DsssPreamble::Long,
        })
    );
}

#[test]
fn association_retains_exact_rsnxe_and_duplicate_count() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut association = [0_u8; 38];
    association[4..10].copy_from_slice(&access_point);
    association[10..16].copy_from_slice(&peer);
    association[16..22].copy_from_slice(&access_point);
    association[24..26].copy_from_slice(&0x0010_u16.to_le_bytes());
    association[28..31].copy_from_slice(&[48, 1, 0]);
    association[31..34].copy_from_slice(&[244, 1, 0x20]);
    association[34..38].copy_from_slice(&[244, 2, 0x40, 0x00]);

    let Some(ApManagementRequest::Association { security, .. }) =
        parse_ap_management_request(&TEST_ADVERTISEMENT, &association, Eui48::new(access_point))
    else {
        panic!("association request must parse");
    };
    assert_eq!(
        security.rsn_ie,
        crate::scan::ElementOccurrence::Once(&association[28..31])
    );
    assert_eq!(security.rsnxe, crate::scan::ElementOccurrence::Repeated);
    assert_eq!(
        security.information_elements,
        crate::scan::ElementList::Complete
    );
}

#[test]
fn association_retains_the_peers_complete_ht40_receive_facts() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut association = [0_u8; 62];
    association[4..10].copy_from_slice(&access_point);
    association[10..16].copy_from_slice(&peer);
    association[16..22].copy_from_slice(&access_point);
    association[28..34].copy_from_slice(&[1, 4, 0x82, 0x84, 0x0c, 0x6c]);
    let channel =
        crate::channel::Channel::ghz2_4(6, crate::channel::ChannelWidth::Mhz40Above).unwrap();
    association[34..].copy_from_slice(&crate::ht::ht_capability_ie(TEST_HT_CAPABILITIES, channel));

    let Some(ApManagementRequest::Association {
        legacy_rates,
        ht_capabilities: Some(ht),
        asked,
        ..
    }) = parse_ap_management_request(&TEST_ADVERTISEMENT, &association, Eui48::new(access_point))
    else {
        panic!("complete HT40 association request must parse");
    };
    assert_eq!(legacy_rates, rates(&[0x02, 0x04, 0x0c, 0x6c]));
    assert!(ht.supports_40_mhz());
    assert!(ht.supports_short_guard_interval(crate::channel::ChannelWidth::Mhz40Above));
    // HT without WMM's element: no QoS client (WMM 1.2.0, 3.1.1).
    assert_eq!(asked.wmm.qos(), crate::data::PeerQos::NonQos);
}

/// An HE client is known by its element, wherever it lies among the others; one that is cut is none. The two elements of
/// the network are answered where the caller gives them, in front of WMM's, and nothing else changes.
#[test]
fn a_client_s_he_is_read_and_the_network_s_is_answered() {
    let mut request = [0_u8; 28].to_vec();
    request[4..10].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    request[10..16].copy_from_slice(&[2, 0, 0, 0, 0, 2]);
    request[16..22].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    request.extend([1, 4, 0x82, 0x84, 0x0c, 0x6c, 255, 1, 36]);
    let element = crate::he::tests::SEED_CAPABILITY;
    let he = |elements: &[u8]| {
        let request = [&request, elements].concat();
        let access_point = Eui48::new([2, 0, 0, 0, 0, 1]);
        match parse_ap_management_request(&TEST_ADVERTISEMENT, &request, access_point) {
            Some(ApManagementRequest::Association {
                he_capabilities, ..
            }) => he_capabilities,
            other => panic!("an association is asked for: {other:?}"),
        }
    };
    let whole = crate::he::parse_he_capabilities(&element).ok();
    assert!(whole.is_some());
    assert_eq!(he(&element), whole);
    assert_eq!(he(&[]), None);
    assert_eq!(he(&element[..element.len() - 1]), None);
    assert_eq!(he(&[255, 3, 35, 0, 0]), None);

    let network = crate::he::tests::ADVERTISED.network(crate::he::BssColor::new(5).unwrap());
    let accepted = ApAssociationAnswer::Accepted(AssociationId::new(1).unwrap());
    let without = body(&response(accepted));
    let with = body(&ApAssociationResponse {
        he: Some(&network),
        ..response(accepted)
    });
    let wmm = TEST_ADVERTISEMENT.wmm.element();
    let before = without.len() - wmm.len();
    assert_eq!(with[..before], without[..before]);
    assert_eq!(with[before..], [&network.elements()[..], &wmm].concat());
}

#[test]
fn complete_response_encoders_own_addresses_sequence_and_status() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut authentication = [0xaa; AP_AUTHENTICATION_RESPONSE_LEN];
    write_open_authentication_response(
        &mut authentication,
        Eui48::new(access_point),
        Eui48::new(peer),
        crate::status::StatusCode::DENIED_NO_MORE_STAS,
        seq(7),
    );
    assert_eq!(&authentication[4..10], &peer);
    assert_eq!(&authentication[10..16], &access_point);
    assert_eq!(&authentication[26..28], &2_u16.to_le_bytes());
    assert_eq!(&authentication[28..30], &17_u16.to_le_bytes());

    let mut association = [0; AP_ASSOCIATION_RESPONSE_LEN];
    response(ApAssociationAnswer::Accepted(
        AssociationId::new(1).unwrap(),
    ))
    .write(&mut association);
    assert_eq!(&association[..2], &0x0010_u16.to_le_bytes());
    assert_eq!(&association[22..24], &0x0080_u16.to_le_bytes());
    assert_eq!(&association[28..30], &0xc001_u16.to_le_bytes());
}

#[test]
fn protected_management_codecs_keep_the_body_after_the_ccmp_header() {
    use crate::{
        ccmp::{CcmpHeader, CcmpKeyId, CcmpPacketNumber},
        management_protection::SaQuery,
    };
    let ap = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let ccmp = CcmpHeader::new(CcmpPacketNumber::new(7).unwrap(), CcmpKeyId::PAIRWISE).encode();
    let query = SaQuery::Request {
        transaction: crate::management_protection::SaQueryTransaction::from_bytes([0x12, 0x34]),
    }
    .encode();
    let mut frame = [0; 64];
    let length = ApProtectedManagementFrame {
        subtype: ApManagementSubtype::Action,
        access_point: Eui48::new(ap),
        peer: Eui48::new(peer),
        sequence_number: seq(9),
        ccmp_header: ccmp,
        body: &query,
    }
    .encode(&mut frame)
    .get();
    assert_eq!(frame[1] & 0x40, 0x40);
    assert_eq!(&frame[24..32], &ccmp);
    assert_eq!(&frame[32..length], &query);
    frame[4..10].copy_from_slice(&ap);
    frame[10..16].copy_from_slice(&peer);
    assert_eq!(
        parse_ap_management_request(&TEST_ADVERTISEMENT, &frame[..length], Eui48::new(ap)),
        Some(ApManagementRequest::SaQuery {
            peer: individual(peer),
            query: SaQuery::Request {
                transaction: crate::management_protection::SaQueryTransaction::from_bytes([
                    0x12, 0x34
                ])
            }
        })
    );
    for subtype in [
        ApManagementSubtype::Deauthentication,
        ApManagementSubtype::Disassociation,
    ] {
        let length = ApProtectedManagementFrame {
            subtype,
            access_point: Eui48::new(ap),
            peer: Eui48::new(peer),
            sequence_number: seq(10),
            ccmp_header: ccmp,
            body: &[3, 0],
        }
        .encode(&mut frame)
        .get();
        frame[4..10].copy_from_slice(&ap);
        frame[10..16].copy_from_slice(&peer);
        let request =
            parse_ap_management_request(&TEST_ADVERTISEMENT, &frame[..length], Eui48::new(ap));
        let reason = crate::status::ReasonCode::DEAUTH_LEAVING;
        let peer = individual(peer);
        assert_eq!(
            request,
            Some(match subtype {
                ApManagementSubtype::Deauthentication => {
                    ApManagementRequest::Deauthentication { peer, reason }
                }
                _ => ApManagementRequest::Disassociation { peer, reason },
            })
        );
        assert!(
            parse_ap_management_request(&TEST_ADVERTISEMENT, &frame[..31], Eui48::new(ap))
                .is_none()
        );
    }
}

/// Each Frame Control bit an access point refuses in a peer's management
/// request refuses it alone: protocol version, To DS, From DS; and in a
/// Probe Request also More Fragments, Protected and a fragment number.
#[test]
fn each_refused_frame_control_bit_refuses_a_management_request() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut authentication = [0_u8; 30];
    authentication[..2].copy_from_slice(&[0xb0, 0x00]);
    authentication[4..10].copy_from_slice(&access_point);
    authentication[10..16].copy_from_slice(&peer);
    authentication[16..22].copy_from_slice(&access_point);
    authentication[26..28].copy_from_slice(&[1, 0]);
    fn parse(frame: &[u8]) -> Option<ApManagementRequest<'_>> {
        parse_ap_management_request(&TEST_ADVERTISEMENT, frame, Eui48::new([2, 0, 0, 0, 0, 1]))
    }
    assert!(parse(&authentication).is_some());
    // Version (bit 0), To DS (bit 8), From DS (bit 9).
    for (octet, bit) in [(0, 0x01), (1, 0x01), (1, 0x02)] {
        let mut refused = authentication;
        refused[octet] ^= bit;
        assert_eq!(parse(&refused), None, "octet {octet} bit {bit:#04x}");
    }

    let mut probe = std::vec![0_u8; 24];
    probe[..2].copy_from_slice(&[0x40, 0x00]);
    probe[4..10].copy_from_slice(&[0xff; 6]);
    probe[10..16].copy_from_slice(&peer);
    probe[16..22].copy_from_slice(&[0xff; 6]);
    probe.extend_from_slice(&[0, 0, 1, 1, 0x82]);
    assert!(matches!(
        parse(&probe),
        Some(ApManagementRequest::Probe { .. })
    ));
    // Version, To DS, From DS, More Fragments, Protected; a fragment
    // number in Sequence Control.
    for (octet, bit) in [
        (0, 0x01),
        (1, 0x01),
        (1, 0x02),
        (1, 0x04),
        (1, 0x40),
        (22, 0x01),
    ] {
        let mut refused = probe.clone();
        refused[octet] ^= bit;
        assert_eq!(parse(&refused), None, "octet {octet} bit {bit:#04x}");
    }
}

/// A PS-Poll needs both marker bits of its AID field and a nonzero AID.
#[test]
fn a_ps_poll_needs_its_marker_and_a_nonzero_association_id() {
    let mut frame = [0_u8; 16];
    frame[..2].copy_from_slice(&[0xa4, 0x00]);
    frame[10..16].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    for (aid, observed) in [
        ([0x23, 0xc1], true),
        ([0x23, 0x41], false),
        ([0x00, 0xc0], false),
        // Above the largest identifier.
        ([0xd8, 0xc7], false),
    ] {
        frame[2..4].copy_from_slice(&aid);
        assert_eq!(PsPoll::parse(&frame).is_some(), observed, "{aid:02x?}");
    }
}

/// The largest association ID is written whole
/// with both marker bits, and read whole from a PS-Poll (IEEE Std
/// 802.11-2024, 9.4.1.8).
#[test]
fn the_largest_association_id_is_written_and_read_whole() {
    let body = body(&response(ApAssociationAnswer::Accepted(
        AssociationId::new(2007).unwrap(),
    )));
    // Capability Information, Status Code, then the AID field.
    assert_eq!(&body[4..6], &[0xd7, 0xc7]);

    let peer = [1, 2, 3, 4, 5, 6];
    let mut frame = [0_u8; 16];
    frame[..2].copy_from_slice(&[0xa4, 0x00]);
    frame[2..4].copy_from_slice(&body[4..6]);
    frame[10..16].copy_from_slice(&peer);
    assert_eq!(
        PsPoll::parse(&frame).map(|poll| poll.association),
        AssociationId::new(2007)
    );
}

#[test]
fn a_management_request_names_the_access_point_in_both_addresses() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let mut frame = [0_u8; 30];
    frame[..2].copy_from_slice(&0x00b0_u16.to_le_bytes());
    frame[4..10].copy_from_slice(&access_point);
    frame[10..16].copy_from_slice(&peer);
    frame[16..22].copy_from_slice(&access_point);
    frame[26..28].copy_from_slice(&1_u16.to_le_bytes());
    let parsed = |frame: &[u8]| {
        parse_ap_management_request(&TEST_ADVERTISEMENT, frame, Eui48::new(access_point)).is_some()
    };
    assert!(parsed(&frame));
    for other in [4, 16] {
        let mut frame = frame;
        frame[other + 5] = 9;
        assert!(!parsed(&frame), "address at {other}");
    }
    for refused in [[0; 6], [3, 0, 0, 0, 0, 2]] {
        let mut frame = frame;
        frame[10..16].copy_from_slice(&refused);
        assert!(!parsed(&frame), "peer {refused:?}");
    }
}

/// An Open System request is its exchange's first frame and carries success:
/// either refuses it alone.
#[test]
fn an_open_authentication_request_is_the_first_frame_with_success() {
    let mut frame = [0_u8; 30];
    frame[0] = 0xb0;
    frame[4..10].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame[10..16].copy_from_slice(&[2, 0, 0, 0, 0, 2]);
    frame[16..22].copy_from_slice(&[2, 0, 0, 0, 0, 1]);
    for (transaction, status, read) in [(1, 0, true), (2, 0, false), (1, 1, false)] {
        frame[26] = transaction;
        frame[28] = status;
        assert_eq!(
            parse_ap_management_request(
                &TEST_ADVERTISEMENT,
                &frame,
                Eui48::new([2, 0, 0, 0, 0, 1])
            )
            .is_some(),
            read
        );
    }
}

/// WMM's Information element is a vendor element of at least six octets whose
/// first five are the Microsoft OUI, type 2 and subtype 0; its Parameter
/// element has subtype 1, the legacy WPA element type 1.
#[test]
fn wmm_and_legacy_wpa_are_vendor_elements_of_their_type() {
    let wpa = |bytes: &[u8]| {
        association_security_observation(
            bytes,
            crate::management::CapabilityInformation::from_bytes([0; 2]),
        )
        .legacy_wpa
            == crate::scan::ElementPresence::Present
    };
    for (bytes, is_wmm, is_wpa) in [
        (&[221, 6, 0, 0x50, 0xf2, 2, 0, 1][..], true, false),
        (&[221, 6, 0, 0x50, 0xf2, 2, 1, 1], false, false),
        (&[221, 5, 0, 0x50, 0xf2, 2, 0], false, false),
        (&[220, 6, 0, 0x50, 0xf2, 2, 0, 1], false, false),
        (&[221, 6, 0, 0x50, 0xf3, 2, 0, 1], false, false),
        (&[221, 4, 0, 0x50, 0xf2, 1], false, true),
        (&[220, 4, 0, 0x50, 0xf2, 1], false, false),
        (&[221, 4, 0, 0x50, 0xf3, 1], false, false),
    ] {
        assert_eq!(
            wmm_information(bytes) == WmmInformation::Present,
            is_wmm,
            "{bytes:?}"
        );
        assert_eq!(wpa(bytes), is_wpa, "{bytes:?}");
    }
}

#[test]
fn a_reassociation_request_is_an_association_after_its_current_access_point() {
    let access_point = [2, 0, 0, 0, 0, 1];
    let peer = [2, 0, 0, 0, 0, 2];
    let elements = [1, 4, 0x82, 0x84, 0x8b, 0x96];
    let request = |subtype: u8, current: &[u8]| {
        let mut frame = std::vec![subtype << 4, 0, 0, 0];
        for address in [access_point, peer, access_point] {
            frame.extend_from_slice(&address);
        }
        frame.extend_from_slice(&[0, 0, 0x21, 0x04, 10, 0]);
        frame.extend_from_slice(current);
        frame.extend_from_slice(&elements);
        frame
    };
    let parse = |frame: &[u8]| match parse_ap_management_request(
        &TEST_ADVERTISEMENT,
        frame,
        Eui48::new(access_point),
    ) {
        Some(ApManagementRequest::Association {
            asked,
            legacy_rates,
            ..
        }) => Some((asked.kind, legacy_rates)),
        _ => None,
    };
    let cck = rates(&[0x02, 0x04, 0x0b, 0x16]);
    let first = parse(&request(0, &[]));
    let again = parse(&request(2, &[2, 0, 0, 0, 0, 9]));
    assert_eq!(first, Some((ApAssociationKind::Association, cck)));
    assert_eq!(again, Some((ApAssociationKind::Reassociation, cck)));
    // Cut inside the current access point's address, it is no request.
    assert_eq!(parse(&request(2, &[2, 0, 0, 0, 0, 9])[..33]), None);

    let mut frame = [0; AP_ASSOCIATION_RESPONSE_LEN];
    for (kind, control) in [
        (ApAssociationKind::Association, 0x10),
        (ApAssociationKind::Reassociation, 0x30),
    ] {
        ApAssociationResponse {
            asked: asked(kind),
            ..response(ApAssociationAnswer::Refused(ApAssociationRefusal::Status(
                StatusCode::INVALID_PMKID,
            )))
        }
        .write(&mut frame);
        assert_eq!(frame[..2], [control, 0]);
        assert_eq!(frame[26..30], [53, 0, 0, 0]);
    }
}

/// Each kind of request is read for WMM's element, wherever its fixed fields
/// end.
#[test]
fn each_kind_of_request_tells_whether_it_had_wmms_element() {
    const RATES: [u8; 6] = [1, 4, 0x82, 0x84, 0x8b, 0x96];
    const INFORMATION: [u8; 9] = [221, 7, 0, 0x50, 0xf2, 2, 0, 1, 0];
    let access_point = [2, 0, 0, 0, 0, 1];
    for (subtype, current, kind) in [
        (0_u8, &[][..], ApAssociationKind::Association),
        (2, &[2, 0, 0, 0, 0, 9], ApAssociationKind::Reassociation),
    ] {
        for (element, wmm) in [
            (&INFORMATION[..], WmmInformation::Present),
            (&[], WmmInformation::Absent),
        ] {
            let mut frame = std::vec![subtype << 4, 0, 0, 0];
            for address in [access_point, [2, 0, 0, 0, 0, 2], access_point] {
                frame.extend_from_slice(&address);
            }
            frame.extend_from_slice(&[0, 0, 0x21, 0x04, 10, 0]);
            for part in [current, &RATES, element] {
                frame.extend_from_slice(part);
            }
            let Some(ApManagementRequest::Association { asked, listens, .. }) =
                parse_ap_management_request(&TEST_ADVERTISEMENT, &frame, Eui48::new(access_point))
            else {
                panic!("a request of {kind:?}");
            };
            assert_eq!(asked, ApAssociationAsked { kind, wmm });
            assert_eq!(listens.get(), 10);
            let qos = match wmm {
                WmmInformation::Present => crate::data::PeerQos::Qos,
                WmmInformation::Absent => crate::data::PeerQos::NonQos,
            };
            assert_eq!(asked.wmm.qos(), qos);
        }
    }
}
