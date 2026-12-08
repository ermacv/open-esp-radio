use super::*;
use crate::beacon::ApBeacon;
use crate::security_policy::ApSecurityPolicy;
use crate::service::{
    AccessPointClientLimit, AccessPointInactiveTimeout, AccessPointPeerStorage,
    ApGroupKeyInstallation,
};
use oer_protocols_ieee80211_core_security_rsn::frames::RsnGtk;
use oer_protocols_ieee80211_core_upper_mac::ccmp::{CcmpPacketNumberStep, SoftwareCcmpKey};
use oer_protocols_ieee80211_wire::{
    ap::profile::{LegacyRates, WmmParameters},
    beacon::AP_BEACON_CAPACITY,
    channel::ChannelWidth,
    extensions::wmm::WmmAcParameters,
    ht::HtLocalCapabilities,
    security::spp::Association,
    sequence::SequenceNumber,
    ssid::Ssid,
};

const AP: [u8; 6] = [0x02, 0, 0, 0, 0, 1];
const PEER: [u8; 6] = [0x02, 0, 0, 0, 0, 2];
const SSID: &[u8] = b"test-ap";
/// The supplicant's RSN element: PSK, CCMP, CCMP.
const SUPPLICANT_RSN: [u8; 22] = [
    0x30, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];

const ADVERTISEMENT: Advertisement = match Advertisement::new(
    LegacyRates::new(
        [0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60],
        [0x6c, 0x12, 0x24, 0x48],
    ),
    HtLocalCapabilities::new(
        oer_protocols_ieee80211_wire::ht::HtCapabilityInfo::from_bytes([0x0c, 0x10]),
        0x03,
        0xff,
        0x01,
    ),
    match WmmParameters::new(
        4,
        oer_protocols_ieee80211_wire::extensions::wmm::Uapsd::NotSupported,
        [WmmAcParameters {
            admission_control_mandatory: false,
            aifsn: oer_portable_bounded::bits::U8::constant::<3>(),
            ecw_min: oer_portable_bounded::bits::U8::constant::<4>(),
            ecw_max: oer_portable_bounded::bits::U8::constant::<10>(),
            txop_limit: oer_protocols_ieee80211_wire::extensions::wmm::TxopLimit::new(0),
        }; 4],
    ) {
        Some(value) => value,
        None => panic!("the WMM parameters fit their fields"),
    },
    oer_protocols_ieee80211_wire::management::CapabilityInformation::from_bytes([0x21, 0x04]),
) {
    Some(value) => value,
    None => panic!("the advertisement leaves Privacy to the security mode"),
};

/// The GTK the test BSS announces, numbered by software.
struct GroupKey;

impl SoftwareCcmpKey for GroupKey {}

impl ApGroupTransmitKey for GroupKey {
    fn installation(&self) -> ApGroupKeyInstallation {
        ApGroupKeyInstallation {
            key_id: GroupKeyId::new(1).unwrap(),
            generation: 3,
        }
    }
}

fn group_key() -> InstalledCcmpTxKey<GroupKey> {
    InstalledCcmpTxKey::install(GroupKey, CcmpPacketNumberStep::ONE)
}

fn channel() -> Channel {
    Channel::ghz2_4(6, ChannelWidth::Mhz20).unwrap()
}

fn engine<'s>(
    storage: &'s mut AccessPointPeerStorage,
    beacon: &'s mut [u8; AP_BEACON_CAPACITY],
) -> ApEngine<'s, Association> {
    let pmk = {
        let mut derivation =
            oer_protocols_ieee80211_core_security_rsn::PmkDerivation::new(b"password", SSID)
                .unwrap();
        loop {
            if let Some(pmk) = derivation.step() {
                break pmk;
            }
        }
    };
    let service = AccessPointService::<Association>::new(
        AP,
        pmk,
        RsnGtk::new(
            GroupKeyId::new(1).unwrap(),
            oer_protocols_ieee80211_wire::eapol::GtkTx::TransmitAndReceive,
            &[0x55; 16],
        ),
        3,
        AccessPointClientLimit::new(2).unwrap(),
        AccessPointInactiveTimeout::default(),
        storage.lend(),
    )
    .unwrap();
    let beacon = ApBeacon::new(
        beacon,
        &ADVERTISEMENT,
        AP,
        &Ssid::new(SSID).unwrap(),
        channel(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        2,
        SequenceNumber::ZERO,
        ApSecurityPolicy::Wpa2Personal,
    )
    .unwrap();
    ApEngine::new(
        service,
        beacon,
        ADVERTISEMENT,
        channel(),
        GroupKeyId::new(1).unwrap(),
    )
}

const fn at(micros: u64) -> Instant {
    Instant::from_micros(micros)
}

/// A management frame of `subtype` from the peer to the AP with `body`.
fn management(subtype: u8, receiver: [u8; 6], bssid: [u8; 6], body: &[u8]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![subtype << 4, 0, 0, 0];
    frame.extend_from_slice(&receiver);
    frame.extend_from_slice(&PEER);
    frame.extend_from_slice(&bssid);
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(body);
    frame
}

fn probe_request() -> std::vec::Vec<u8> {
    let mut body = std::vec![0, SSID.len() as u8];
    body.extend_from_slice(SSID);
    body.extend_from_slice(&[1, 4, 0x82, 0x84, 0x8b, 0x96]);
    management(4, [0xff; 6], [0xff; 6], &body)
}

fn authentication() -> std::vec::Vec<u8> {
    management(11, AP, AP, &[0, 0, 1, 0, 0, 0])
}

fn association_request() -> std::vec::Vec<u8> {
    let mut body = std::vec![0x31, 0x04, 10, 0];
    body.extend_from_slice(&[0, SSID.len() as u8]);
    body.extend_from_slice(SSID);
    body.extend_from_slice(&[1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24]);
    body.extend_from_slice(&[50, 4, 0x30, 0x48, 0x60, 0x6c]);
    body.extend_from_slice(&SUPPLICANT_RSN);
    management(0, AP, AP, &body)
}

/// A To-DS data frame from the peer to the BSS carrying `ether_type`.
fn uplink(ether_type: u16, payload: &[u8]) -> std::vec::Vec<u8> {
    let mut frame = std::vec![0x08, 0x01, 0, 0];
    frame.extend_from_slice(&AP);
    frame.extend_from_slice(&PEER);
    frame.extend_from_slice(&[0x02, 0, 0, 0, 0, 9]);
    frame.extend_from_slice(&[0x10, 0]);
    frame.extend_from_slice(&[0xaa, 0xaa, 3, 0, 0, 0]);
    frame.extend_from_slice(&ether_type.to_be_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// Run the open authentication and the RSN association of the peer.
fn associate(engine: &mut ApEngine<'_, Association>) {
    let mut output = [0; 512];
    let request = authentication();
    let received = engine
        .receive(
            &request,
            Integrity::Unverified,
            at(1),
            Some([7; 32]),
            1,
            &mut output,
        )
        .unwrap();
    assert!(matches!(
        received,
        ApReceived::Respond {
            after: ApAfter::Nothing,
            ..
        }
    ));
    let request = association_request();
    let received = engine
        .receive(
            &request,
            Integrity::Unverified,
            at(2),
            Some([7; 32]),
            1,
            &mut output,
        )
        .unwrap();
    assert_eq!(
        received,
        ApReceived::Respond {
            frame: ApFrame {
                len: match received {
                    ApReceived::Respond { frame, .. } => frame.len,
                    _ => 0,
                },
                kind: ApFrameKind::Management { peer: PEER },
            },
            after: ApAfter::BeginWpa2 { peer: PEER },
        }
    );
}

#[test]
fn a_probe_for_the_bss_is_answered_once_per_interval() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let mut engine = engine(&mut storage, &mut beacon);
    let mut output = [0; 512];
    let probe = probe_request();
    let ApReceived::Respond { frame, after } = engine
        .receive(
            &probe,
            Integrity::Unverified,
            at(0),
            Some([0; 32]),
            0,
            &mut output,
        )
        .unwrap()
    else {
        panic!("the probe is answered");
    };
    assert_eq!(frame.kind, ApFrameKind::Management { peer: PEER });
    assert_eq!(after, ApAfter::Nothing);
    // A Probe Response, from the BSS, to the peer.
    assert_eq!(output[0], 0x50);
    assert_eq!(output[4..10], PEER);
    assert_eq!(output[16..22], AP);
    let again = engine
        .receive(
            &probe,
            Integrity::Unverified,
            at(9_999),
            Some([0; 32]),
            0,
            &mut output,
        )
        .unwrap();
    assert_eq!(again, ApReceived::Nothing);
    let later = engine
        .receive(
            &probe,
            Integrity::Unverified,
            at(10_000),
            Some([0; 32]),
            0,
            &mut output,
        )
        .unwrap();
    assert!(matches!(later, ApReceived::Respond { .. }));
}

#[test]
fn an_rsn_association_starts_the_handshake_and_its_eapol_reaches_the_authenticator() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let mut engine = engine(&mut storage, &mut beacon);
    associate(&mut engine);
    let message1 = engine.begin_wpa2(PEER).unwrap();
    let (frame, _context) = message1.into_parts();
    let mut output = [0; 512];
    let written = engine.write_eapol(&frame, &mut output).unwrap();
    assert_eq!(written.kind, ApFrameKind::Management { peer: PEER });
    // A From-DS data frame to the peer with the EAPOL EtherType.
    assert_eq!(output[1] & 0x03, 0x02);
    assert_eq!(output[4..10], PEER);
    assert_eq!(output[30..32], EtherType::EAPOL.octets());
    // The peer's EAPOL comes to the authenticator; its other data does not
    // reach the network before it is authorized.
    let eapol = uplink(EtherType::EAPOL.value(), &[1, 3, 0, 0]);
    assert_eq!(
        engine
            .receive(
                &eapol,
                Integrity::Unverified,
                at(3),
                Some([0; 32]),
                0,
                &mut output
            )
            .unwrap(),
        ApReceived::Eapol {
            peer: PEER,
            body: &[1, 3, 0, 0],
        }
    );
    let ip = uplink(0x0800, &[0x45]);
    assert_eq!(
        engine
            .receive(
                &ip,
                Integrity::Unverified,
                at(3),
                Some([0; 32]),
                0,
                &mut output
            )
            .unwrap(),
        ApReceived::Nothing
    );
    // A malformed EAPOL-Key frame changes nothing.
    assert!(matches!(
        engine.eapol(PEER, &[1, 3, 0, 0], &group_key()).unwrap(),
        ApEapol::Nothing
    ));
}

#[test]
fn the_network_reaches_only_an_authorized_peer_and_the_group() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let mut engine = engine(&mut storage, &mut beacon);
    associate(&mut engine);
    assert_eq!(
        engine
            .plan_msdu(PEER, AP, EtherType::new(0x0800), WmmUserPriority::UP0)
            .unwrap(),
        None,
        "the peer is not authorized"
    );
    let group = engine
        .plan_msdu([0xff; 6], AP, EtherType::new(0x0806), WmmUserPriority::UP6)
        .unwrap()
        .unwrap();
    assert_eq!(group.kind(), ApFrameKind::Group);
    assert_eq!(
        group.tid(),
        WmmUserPriority::UP0,
        "a group frame is best effort"
    );
    // A non-QoS header: the prefix is two octets shorter than the longest.
    assert_eq!(group.prefix_len(), 24 + CCMP_HEADER_LEN + 8);
    let mut region = [0xee; 128];
    region[42..44].copy_from_slice(&[1, 2]);
    let written = engine.write_in_place(group, &mut region, 42, 2).unwrap();
    assert!(
        written.moved,
        "the payload moved down to the shorter prefix"
    );
    assert_eq!(written.frame.kind, ApFrameKind::Group);
    assert_eq!(written.frame.len, 24 + CCMP_HEADER_LEN + 8 + 2);
    // Protected, From-DS, to the group, with room for the CCMP header.
    assert_eq!(region[1], 0x42);
    assert_eq!(region[4..10], [0xff; 6]);
    assert_eq!(region[24..32], [0; CCMP_HEADER_LEN]);
    assert_eq!(region[32..40], [0xaa, 0xaa, 3, 0, 0, 0, 0x08, 0x06]);
    assert_eq!(region[40..42], [1, 2]);
}

/// A region that does not hold the MPDU refuses it before its sequence
/// number is drawn: the next frame takes the number the refused one would
/// have.
#[test]
fn an_in_place_write_that_does_not_fit_draws_no_sequence_number() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let mut engine = engine(&mut storage, &mut beacon);
    let group = engine
        .plan_msdu([0xff; 6], AP, EtherType::new(0x0800), WmmUserPriority::UP0)
        .unwrap()
        .unwrap();
    let mut region = [0; 64];
    assert_eq!(
        engine.write_in_place(group, &mut region, 42, 40),
        Err(ApEngineError::Output),
        "the payload lies past the region"
    );
    assert_eq!(
        engine.write_in_place(group, &mut region, 30, 4),
        Err(ApEngineError::Output),
        "the prefix is longer than the payload's offset"
    );
    assert!(region.iter().all(|octet| *octet == 0), "nothing written");
    let first = engine.write_in_place(group, &mut region, 40, 4).unwrap();
    assert!(
        !first.moved,
        "a prefix of the payload's offset moves nothing"
    );
    let control = |region: &[u8]| u16::from_le_bytes([region[22], region[23]]);
    let sequence = control(&region);
    let _second = engine.write_in_place(group, &mut region, 40, 4).unwrap();
    assert_eq!(
        control(&region),
        sequence.wrapping_add(16),
        "the next number"
    );
}

#[test]
fn the_beacon_follows_the_tsf_from_its_restart() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let mut engine = engine(&mut storage, &mut beacon);
    let mut output = [0; 512];
    assert!(engine.beacon(at(5), &mut output).unwrap().is_none());
    assert_eq!(engine.next_beacon(), None, "no TSF runs");
    engine.tsf_started(at(1_000));
    assert_eq!(engine.next_beacon(), Some(at(1_000)));
    let (frame, fresh, _context) = engine.beacon(at(1_250), &mut output).unwrap().unwrap();
    assert_eq!(frame.kind, ApFrameKind::Beacon);
    // The Timestamp is the transmitter's: the beacon leaves the engine with
    // it zero, whatever the TSF reads at the preparation.
    assert_eq!(output[24..32], [0; 8]);
    // Fresh until the next TBTT on the TSF, one interval (100 TU) on.
    assert_eq!(fresh, at(1_000 + 102_400));
    assert_eq!(engine.next_beacon(), Some(fresh));
    assert!(engine.beacon(at(50_000), &mut output).unwrap().is_none());
    engine.tsf_stopped();
    assert_eq!(engine.next_beacon(), None);
}

/// A retried Open System request of a peer that went on keeps its state;
/// a new one, and the retry of a peer that only authenticated, authenticate
/// again.
#[test]
fn only_a_retry_of_a_peer_that_went_on_keeps_its_state() {
    for (associated, retried, kept) in [
        (true, true, true),
        (true, false, false),
        (false, true, false),
        (false, false, false),
    ] {
        let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
        let mut engine = engine(&mut storage, &mut beacon);
        let mut output = [0; 512];
        let mut send = |engine: &mut ApEngine<'_, Association>, frame: &[u8], now| {
            engine
                .receive(
                    frame,
                    Integrity::Unverified,
                    at(now),
                    Some([7; 32]),
                    1,
                    &mut output,
                )
                .unwrap();
        };
        if associated {
            associate(&mut engine);
        } else {
            send(&mut engine, &authentication(), 1);
        }
        let before = engine
            .service()
            .peer_status(PEER)
            .unwrap()
            .association_identity();
        let mut request = authentication();
        if retried {
            request[1] |= 0x08;
        }
        send(&mut engine, &request, 3);
        let after = engine.service().peer_status(PEER).unwrap();
        assert_eq!(
            after.association_identity() == before,
            kept,
            "{associated} {retried}"
        );
        if !kept {
            assert_eq!(after.phase, ApPeerPhase::Authenticated);
        }
    }
}

#[test]
fn a_departing_peer_is_forgotten() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let mut engine = engine(&mut storage, &mut beacon);
    associate(&mut engine);
    let mut output = [0; 512];
    let deauthentication = management(12, AP, AP, &[3, 0]);
    assert_eq!(
        engine
            .receive(
                &deauthentication,
                Integrity::Unverified,
                at(4),
                Some([0; 32]),
                0,
                &mut output
            )
            .unwrap(),
        ApReceived::PeerLeft { peer: PEER }
    );
    assert!(engine.service().peer_status(PEER).is_none());
}

mod handshake {
    use super::*;
    use oer_portable_aes_software::SoftwareAes128;
    use oer_protocols_ieee80211_core_security_rsn::{
        Ptk, PtkContext,
        frames::{OwnedAssociationSecurityIes, OwnedRsnIe, RsnTxFrame},
    };
    use oer_protocols_ieee80211_wire::ccmp::{CcmpHeader, CcmpKeyId, CcmpPacketNumber};

    const ANONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
        oer_protocols_ieee80211_wire::eapol::Nonce::new([7; 32]);
    const SNONCE: oer_protocols_ieee80211_wire::eapol::Nonce =
        oer_protocols_ieee80211_wire::eapol::Nonce::new([8; 32]);

    fn ptk() -> Ptk {
        let mut derivation =
            oer_protocols_ieee80211_core_security_rsn::PmkDerivation::new(b"password", SSID)
                .unwrap();
        let pmk = loop {
            if let Some(pmk) = derivation.step() {
                break pmk;
            }
        };
        pmk.derive_ptk(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            PtkContext {
                authenticator_address: Eui48::new(AP),
                supplicant_address: Eui48::new(PEER),
                authenticator_nonce: ANONCE,
                supplicant_nonce: SNONCE,
            },
        )
    }

    fn message2(replay: u64) -> std::vec::Vec<u8> {
        let rsn_ie = OwnedRsnIe::<64>::try_copy(&SUPPLICANT_RSN).unwrap();
        let ies = OwnedAssociationSecurityIes::<128>::try_copy(&rsn_ie, &[]).unwrap();
        RsnTxFrame::<512>::message2_with_security_ies(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            Eui48::new(AP),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
            SNONCE,
            &ies,
        )
        .authenticate(&ptk(), &mut SoftwareAes128)
        .unwrap()
        .as_bytes()
        .to_vec()
    }

    fn message4(replay: u64) -> std::vec::Vec<u8> {
        RsnTxFrame::<512>::message4(
            oer_protocols_ieee80211_wire::security::rsn::Akm::Psk,
            Eui48::new(AP),
            oer_protocols_ieee80211_wire::eapol::ReplayCounter::new(replay),
        )
        .authenticate(&ptk(), &mut SoftwareAes128)
        .unwrap()
        .as_bytes()
        .to_vec()
    }

    /// A data uplink as the hardware hands one over after its decryption:
    /// the protected header, the CCMP header and the plaintext.
    fn protected_uplink(ether_type: u16, payload: &[u8], pn: u64) -> std::vec::Vec<u8> {
        let mut frame = std::vec![0x08, 0x41, 0, 0];
        frame.extend_from_slice(&AP);
        frame.extend_from_slice(&PEER);
        frame.extend_from_slice(&AP);
        frame.extend_from_slice(&[0, 0]);
        frame.extend_from_slice(
            &CcmpHeader::new(CcmpPacketNumber::new(pn).unwrap(), CcmpKeyId::PAIRWISE).encode(),
        );
        frame.extend_from_slice(&[0xaa, 0xaa, 0x03, 0, 0, 0]);
        frame.extend_from_slice(&ether_type.to_be_bytes());
        frame.extend_from_slice(payload);
        frame
    }

    fn replay_counter(transmit: ApEapolTransmit<AP_EAPOL_CAPACITY>) -> u64 {
        let (frame, _) = transmit.into_parts();
        frame.key_frame().unwrap().replay_counter().get()
    }

    #[test]
    fn the_pairwise_key_goes_in_before_message3_and_the_port_opens_only_with_message4() {
        let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
        let mut engine = engine(&mut storage, &mut beacon);
        associate(&mut engine);
        let (message1, context) = engine.begin_wpa2(PEER).unwrap().into_parts();
        let replay1 = message1.key_frame().unwrap().replay_counter().get();
        engine
            .eapol_sent(
                context,
                oer_protocols_ieee80211_core_upper_mac::rate_control::MpduOutcome::Acknowledged,
                at(10),
            )
            .unwrap();
        let group = group_key();

        // A verified Message 2 asks for the key first and holds Message 3.
        let ApEapol::Install { peer, message3 } =
            engine.eapol(PEER, &message2(replay1), &group).unwrap()
        else {
            panic!("a verified Message 2 installs the pairwise key");
        };
        assert_eq!(peer, PEER);
        let (key, address) = engine.pairwise_key(PEER).unwrap();
        assert_eq!(address.get(), Eui48::new(PEER));
        assert_eq!(
            key.as_bytes(),
            oer_protocols_ieee80211_contracts_security::Ccmp128Key::new(
                ptk().temporal_key().as_bytes()
            )
            .as_bytes()
        );
        // The port stays closed before the key is in.
        assert!(engine.authorize(PEER, at(11)).is_err());
        engine.pairwise_installed(PEER).unwrap();
        let (message3, context) = message3.into_parts();
        let replay3 = message3.key_frame().unwrap().replay_counter().get();
        engine
            .eapol_sent(
                context,
                oer_protocols_ieee80211_core_upper_mac::rate_control::MpduOutcome::Acknowledged,
                at(12),
            )
            .unwrap();

        // The repeated Message 2 of the same PTK installs nothing again.
        assert!(!matches!(
            engine.eapol(PEER, &message2(replay1), &group).unwrap(),
            ApEapol::Install { .. }
        ));
        // Message 3's retry is a transmission, never an installation.
        let retry = engine
            .due_retry(engine.deadline().unwrap().max(at(13)), &group)
            .unwrap();
        let Some(ApDue::Transmit(retry)) = retry else {
            panic!("the Message 3 timeout retransmits");
        };
        let replay_retry = replay_counter(retry);
        assert!(replay_retry > replay3);

        // The station's Message 4 to the retry comes protected: the installed
        // key reads it while the port is closed, and the port's data does not
        // pass yet.
        let mut output = [0; 512];
        let data = protected_uplink(0x0800, &[0x45], 1);
        assert_eq!(
            engine
                .receive(
                    &data,
                    Integrity::DecryptedAndVerified,
                    at(14),
                    None,
                    0,
                    &mut output
                )
                .unwrap(),
            ApReceived::Nothing
        );
        let eapol = message4(replay_retry);
        let frame = protected_uplink(EtherType::EAPOL.value(), &eapol, 2);
        let ApReceived::Eapol { body, .. } = engine
            .receive(
                &frame,
                Integrity::DecryptedAndVerified,
                at(15),
                None,
                0,
                &mut output,
            )
            .unwrap()
        else {
            panic!("the protected Message 4 reaches the authenticator");
        };
        let body = body.to_vec();
        assert!(matches!(
            engine.eapol(PEER, &body, &group).unwrap(),
            ApEapol::Authorize { peer: PEER }
        ));
        engine.authorize(PEER, at(16)).unwrap();
        // Clear data is not the authorized peer's in a protected BSS.
        assert_eq!(
            engine
                .receive(
                    &uplink(0x0800, &[0x45]),
                    Integrity::Unverified,
                    at(17),
                    None,
                    0,
                    &mut output
                )
                .unwrap(),
            ApReceived::Nothing
        );
        let data = protected_uplink(0x0800, &[0x45], 3);
        assert!(matches!(
            engine
                .receive(
                    &data,
                    Integrity::DecryptedAndVerified,
                    at(17),
                    None,
                    0,
                    &mut output
                )
                .unwrap(),
            ApReceived::Msdu(_)
        ));
    }
}

/// A group frame's queue is the group's, best effort; a destination that is
/// no authorized peer has no queue: its MSDU does not go.
#[test]
fn a_frame_s_queue_is_its_authorized_peer_s_or_the_group_s() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let mut engine = engine(&mut storage, &mut beacon);
    assert_eq!(
        engine.queue_of([0xff; 6], WmmUserPriority::UP6),
        Some((None, WmmUserPriority::UP0)),
        "the group goes as best effort"
    );
    assert_eq!(engine.queue_of(PEER, WmmUserPriority::UP6), None, "no peer");
    associate(&mut engine);
    assert_eq!(
        engine.queue_of(PEER, WmmUserPriority::UP6),
        None,
        "associated, not authorized"
    );
}

#[test]
fn the_network_takes_what_is_for_the_access_point_or_a_group() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let engine = engine(&mut storage, &mut beacon);
    for (destination, delivered) in [
        (AP, true),
        ([0xff; 6], true),
        ([1, 0, 0x5e, 0, 0, 1], true),
        ([2, 0, 0, 0, 0, 3], false),
    ] {
        let msdu = ApMsdu {
            destination,
            source: PEER,
            ether_type: EtherType::new(0x0800),
            payload: &[],
        };
        assert_eq!(engine.delivers(&msdu), delivered, "{destination:?}");
    }
}

/// An open BSS starts no handshake and passes the clear data of its peer.
#[test]
fn an_open_bss_passes_clear_data_without_a_handshake() {
    let (mut storage, mut beacon) = (AccessPointPeerStorage::new(), [0; AP_BEACON_CAPACITY]);
    let service = AccessPointService::<Association>::new_open(
        AP,
        AccessPointClientLimit::new(2).unwrap(),
        AccessPointInactiveTimeout::default(),
        storage.lend(),
    )
    .unwrap();
    let beacon = ApBeacon::new(
        &mut beacon,
        &ADVERTISEMENT,
        AP,
        &Ssid::new(SSID).unwrap(),
        channel(),
        oer_protocols_ieee80211_wire::tsf::TimeUnits::new(100),
        2,
        SequenceNumber::ZERO,
        ApSecurityPolicy::Open,
    )
    .unwrap();
    let mut engine = ApEngine::new(
        service,
        beacon,
        ADVERTISEMENT,
        channel(),
        GroupKeyId::new(1).unwrap(),
    );
    let mut output = [0; 512];
    let mut open = association_request();
    // Capability Information without Privacy, and no RSN element.
    open[24] &= !0x10;
    open.truncate(open.len() - SUPPLICANT_RSN.len());
    for request in [authentication(), open] {
        let received = engine
            .receive(
                &request,
                Integrity::Unverified,
                at(1),
                Some([7; 32]),
                1,
                &mut output,
            )
            .unwrap();
        assert!(
            matches!(
                received,
                ApReceived::Respond {
                    after: ApAfter::Nothing,
                    ..
                }
            ),
            "{received:?}"
        );
    }
    let data = uplink(0x0800, &[0x45]);
    let received = engine
        .receive(&data, Integrity::Unverified, at(2), None, 0, &mut output)
        .unwrap();
    assert!(matches!(received, ApReceived::Msdu(_)), "{received:?}");
}
