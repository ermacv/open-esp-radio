use super::transmit::{BipTransmitError, BipTransmitter};
use super::*;
use crate::frames::{RsnBigtk, RsnIgtk};
use oer_portable_crypto_software_aes::SoftwareAes128;
use oer_protocols_ieee80211_wire::bip::BigtkKeyId;
use oer_protocols_ieee80211_wire::bip::MANAGEMENT_MIC_ELEMENT_LEN;

use std::vec::Vec;

/// A group-addressed Deauthentication with Retry and Power Management set,
/// reason 7, protected under IGTK 4 at IPN 9. The MIC was computed
/// independently with Python's cryptography CMAC.
fn deauthentication(mic: [u8; 8], ipn: u8) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend_from_slice(&[0xc0, 0x18, 0, 0]);
    frame.extend_from_slice(&[0xff; 6]);
    frame.extend_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame.extend_from_slice(&[2, 0, 0, 0, 0, 1]);
    frame.extend_from_slice(&[0x10, 0x00]);
    frame.extend_from_slice(&[7, 0]);
    frame.extend_from_slice(&[76, 16, 4, 0, ipn, 0, 0, 0, 0, 0]);
    frame.extend_from_slice(&mic);
    frame
}

const MIC: [u8; 8] = [0xeb, 0x79, 0x2a, 0x77, 0x23, 0x5b, 0xf1, 0x7a];

fn receiver(ipn: u8) -> BipReceiver<oer_protocols_ieee80211_wire::bip::IgtkKeyId> {
    BipReceiver::new(&RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([ipn, 0, 0, 0, 0, 0]),
        &[0x77; 16],
    ))
}

#[test]
fn a_frame_under_the_igtk_verifies_once() {
    let mut bip = receiver(8);
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Ok(())
    );
    // The same IPN again is a replay.
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Err(BipReceiveError::Replay)
    );
}

#[test]
fn a_changed_frame_or_mic_fails() {
    let mut bip = receiver(8);
    let mut frame = deauthentication(MIC, 9);
    frame[24] = 8;
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &frame),
        Err(BipReceiveError::Frame(BipError::InvalidMic))
    );
    let mut mic = MIC;
    mic[0] ^= 1;
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(mic, 9)),
        Err(BipReceiveError::Frame(BipError::InvalidMic))
    );
    // A failed frame advances nothing.
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Ok(())
    );
}

#[test]
fn an_ipn_not_above_the_kde_ipn_is_a_replay() {
    let mut bip = receiver(9);
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Err(BipReceiveError::Replay)
    );
}

#[test]
fn a_frame_without_its_mic_element_or_another_key_fails() {
    let mut bip = receiver(8);
    let mut frame = deauthentication(MIC, 9);
    frame[26] = 75;
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &frame),
        Err(BipReceiveError::Frame(BipError::MissingManagementMic))
    );
    let mut frame = deauthentication(MIC, 9);
    frame[28] = 5;
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &frame),
        Err(BipReceiveError::Frame(BipError::UnknownKeyId))
    );
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &[0; 30]),
        Err(BipReceiveError::Frame(BipError::Truncated))
    );
}

#[test]
fn a_data_frame_with_a_management_mic_tail_is_refused_without_advancing_the_ipn() {
    let mut bip = receiver(8);
    let mut data = deauthentication(MIC, 9);
    data[0] = 0x08;
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &data),
        Err(BipReceiveError::Frame(BipError::NotManagement))
    );
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Ok(())
    );
}

#[test]
fn a_repeated_igtk_keeps_its_replay_state_and_a_new_one_resets_it() {
    let mut bip = receiver(8);
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Ok(())
    );
    // The same IGTK redelivered with an older IPN.
    bip.rekey(&RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([2, 0, 0, 0, 0, 0]),
        &[0x77; 16],
    ));
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Err(BipReceiveError::Replay)
    );
    // Another IGTK starts from its own IPN.
    bip.rekey(&RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Five,
        BipPacketNumber::from_bytes([2, 0, 0, 0, 0, 0]),
        &[0x11; 16],
    ));
    assert_eq!(
        bip.key_id(),
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Five
    );
}

#[test]
fn a_transmitter_reproduces_the_independent_mic_and_advances_its_ipn() {
    let igtk = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([8, 0, 0, 0, 0, 0]),
        &[0x77; 16],
    );
    let mut transmitter = BipTransmitter::new(&igtk);
    let expected = deauthentication(MIC, 9);
    let mut frame = [0_u8; 26 + MANAGEMENT_MIC_ELEMENT_LEN];
    frame[..26].copy_from_slice(&expected[..26]);
    assert_eq!(transmitter.protect(&mut SoftwareAes128, &mut frame), Ok(()));
    assert_eq!(frame[..], expected[..]);

    let mut receiver = BipReceiver::new(&igtk);
    assert_eq!(receiver.verify(&mut SoftwareAes128, &frame), Ok(()));
    let mut next = [0_u8; 26 + MANAGEMENT_MIC_ELEMENT_LEN];
    next[..26].copy_from_slice(&expected[..26]);
    transmitter.protect(&mut SoftwareAes128, &mut next).unwrap();
    assert_eq!(next[30], 10);
    assert_eq!(receiver.verify(&mut SoftwareAes128, &next), Ok(()));
    assert_eq!(
        transmitter.protect(&mut SoftwareAes128, &mut next[..30]),
        Err(BipTransmitError::InvalidFrame)
    );
    assert_eq!(transmitter.packet_number(), [10, 0, 0, 0, 0, 0]);
}

#[test]
fn transmit_ipns_never_wrap_and_failed_capacity_checks_consume_nothing() {
    let igtk = crate::frames::RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([0xfe, 0xff, 0xff, 0xff, 0xff, 0xff]),
        &[0x66; 16],
    );
    let mut sender = BipTransmitter::new(&igtk);
    let mut receiver = BipReceiver::new(&igtk);
    let mut packet = [0; 26 + MANAGEMENT_MIC_ELEMENT_LEN];
    packet[0] = 0xd0;
    packet[4..10].fill(0xff);
    packet[10..22].fill(2);
    packet[24..26].copy_from_slice(&[0, 4]);
    let original = packet;
    assert_eq!(
        sender.protect(&mut SoftwareAes128, &mut packet[..26]),
        Err(BipTransmitError::InvalidFrame)
    );
    assert_eq!(packet, original);
    assert_eq!(sender.packet_number(), igtk.packet_number().to_bytes());
    sender.protect(&mut SoftwareAes128, &mut packet).unwrap();
    assert_eq!(sender.packet_number(), [0xff; 6]);
    assert_eq!(&packet[30..36], &[0xff; 6]);
    assert_eq!(receiver.verify(&mut SoftwareAes128, &packet), Ok(()));
    assert_eq!(
        receiver.verify(&mut SoftwareAes128, &packet),
        Err(BipReceiveError::Replay)
    );
    let saved = packet;
    for _ in 0..2 {
        assert_eq!(
            sender.protect(&mut SoftwareAes128, &mut packet),
            Err(BipTransmitError::Exhausted)
        );
        assert_eq!(sender.packet_number(), [0xff; 6]);
        assert_eq!(packet, saved);
    }
    // A correctly authenticated, older IPN cannot roll back the maximum frontier.
    let older = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([0xfd, 0xff, 0xff, 0xff, 0xff, 0xff]),
        &[0x66; 16],
    );
    BipTransmitter::new(&older)
        .protect(&mut SoftwareAes128, &mut packet)
        .unwrap();
    assert_eq!(
        receiver.verify(&mut SoftwareAes128, &packet),
        Err(BipReceiveError::Replay)
    );

    let exhausted = crate::frames::RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([0xff; 6]),
        &[0x66; 16],
    );
    let mut sender = BipTransmitter::new(&exhausted);
    let saved = packet;
    for _ in 0..2 {
        assert_eq!(
            sender.protect(&mut SoftwareAes128, &mut packet),
            Err(BipTransmitError::Exhausted)
        );
        assert_eq!(sender.packet_number(), exhausted.packet_number().to_bytes());
        assert_eq!(packet, saved);
    }
}

#[test]
fn invalid_lengths_do_not_mutate_the_frame_or_consume_an_ipn() {
    let igtk = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([0; 6]),
        &[0x77; 16],
    );
    let mut sender = BipTransmitter::new(&igtk);
    let mut frame = [0xab; 64];
    // Nothing, no more than a header, and one octet short of a header with its element.
    for protected in [0, 24, 24 + MANAGEMENT_MIC_ELEMENT_LEN - 1] {
        assert_eq!(
            sender.protect(&mut SoftwareAes128, &mut frame[..protected]),
            Err(BipTransmitError::InvalidFrame)
        );
        assert_eq!(frame, [0xab; 64]);
        assert_eq!(sender.packet_number(), [0; 6]);
    }
}

#[test]
fn ipn_advancement_carries_octets_and_refuses_both_domain_and_integer_overflow() {
    use oer_protocols_ieee80211_core_upper_mac::packet_number::{PacketNumberExhausted, advance};

    let last = BipPacketNumber::from_bytes([0xff, 0, 0, 0, 0, 0]);
    assert_eq!(advance(last, 1).unwrap().to_bytes(), [0, 1, 0, 0, 0, 0]);
    assert_eq!(advance(last, u64::MAX), Err(PacketNumberExhausted));
    let maximum = BipPacketNumber::from_bytes([0xff; 6]);
    assert_eq!(advance(maximum, 1), Err(PacketNumberExhausted));
    assert_eq!(maximum.to_bytes(), [0xff; 6]);
}

#[test]
fn forged_higher_ipns_and_repeated_key_delivery_cannot_roll_back_the_frontier() {
    let mut bip = receiver(8);
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 100)),
        Err(BipReceiveError::Frame(BipError::InvalidMic))
    );
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &deauthentication(MIC, 9)),
        Ok(())
    );
    bip.rekey(&RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([10, 0, 0, 0, 0, 0]),
        &[0x77; 16],
    ));
    bip.rekey(&RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([0; 6]),
        &[0x77; 16],
    ));
    let igtk = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([9, 0, 0, 0, 0, 0]),
        &[0x77; 16],
    );
    let mut sender = BipTransmitter::new(&igtk);
    let mut frame = deauthentication(MIC, 9);
    sender.protect(&mut SoftwareAes128, &mut frame).unwrap();
    assert_eq!(
        bip.verify(&mut SoftwareAes128, &frame),
        Err(BipReceiveError::Replay)
    );
    sender.protect(&mut SoftwareAes128, &mut frame).unwrap();
    assert_eq!(bip.verify(&mut SoftwareAes128, &frame), Ok(()));
    // New material starts its own epoch, even when it reuses the Key ID.
    let replacement = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([0; 6]),
        &[0x11; 16],
    );
    bip.rekey(&replacement);
    BipTransmitter::new(&replacement)
        .protect(&mut SoftwareAes128, &mut frame)
        .unwrap();
    assert_eq!(bip.verify(&mut SoftwareAes128, &frame), Ok(()));
}

/// A BIP owner erases its IGTK, as its array was, and keeps the public key
/// identifier and IPN frontier.
#[test]
fn bip_owners_erase_their_igtk() {
    use zeroize::Zeroize;
    let igtk = RsnIgtk::new(
        oer_protocols_ieee80211_wire::bip::IgtkKeyId::Four,
        BipPacketNumber::from_bytes([3, 0, 0, 0, 0, 0]),
        &[0x77; 16],
    );
    let mut receiver = BipReceiver::new(&igtk);
    let mut transmitter = BipTransmitter::new(&igtk);
    receiver.zeroize();
    transmitter.zeroize();
    assert_eq!(receiver.key.as_bytes(), &[0; 16]);
    assert_eq!(transmitter.key.as_bytes(), &[0; 16]);
    assert_eq!(igtk.key().as_bytes(), &[0x77; 16]);
    assert_eq!(transmitter.packet_number(), [3, 0, 0, 0, 0, 0]);
}

/// A beacon that an access point protected, as another station's radio heard it, proves itself under the BIGTK
/// that its Group Message 1 brought. Its Timestamp, which the access point wrote behind the MIC, may be any; no other
/// octet may.
///
/// SOURCE: the stand, run `station-1798502076982935664`, 2026-12-29: hostapd 2.12 (`lab/linux-net/hostapd`,
/// `beacon_prot=1`) over an Intel radio, heard by the router's. The network was made for the capture: its address is
/// nobody's, and its password was used for that run alone. A program apart from this code (Python's `cryptography`)
/// derived the key from the password and the captured handshakes, and verified the same MIC.
#[test]
fn a_captured_beacon_proves_itself_but_for_its_timestamp() {
    const KEY: [u8; 16] = [
        0xa1, 0x0d, 0xfb, 0x35, 0x87, 0xff, 0x7e, 0x9c, 0x67, 0x1a, 0x30, 0xb6, 0x47, 0xd4, 0x16,
        0x13,
    ];
    const BEACON: [u8; 223] = [
        0x80, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02, 0x00, 0x00, 0x00, 0x00,
        0x0d, 0x02, 0x00, 0x00, 0x00, 0x00, 0x0d, 0xa0, 0x16, 0x0e, 0x82, 0xce, 0x01, 0x00, 0x00,
        0x00, 0x00, 0x64, 0x00, 0x11, 0x04, 0x00, 0x0e, 0x6f, 0x65, 0x72, 0x2d, 0x62, 0x65, 0x61,
        0x63, 0x6f, 0x6e, 0x2d, 0x37, 0x33, 0x30, 0x01, 0x08, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12,
        0x18, 0x24, 0x03, 0x01, 0x0d, 0x05, 0x04, 0x00, 0x02, 0x00, 0x00, 0x2a, 0x01, 0x04, 0x32,
        0x04, 0x30, 0x48, 0x60, 0x6c, 0x30, 0x18, 0x01, 0x00, 0x00, 0x0f, 0xac, 0x04, 0x01, 0x00,
        0x00, 0x0f, 0xac, 0x04, 0x02, 0x00, 0x00, 0x0f, 0xac, 0x02, 0x00, 0x0f, 0xac, 0x06, 0x8c,
        0x00, 0x3b, 0x02, 0x51, 0x00, 0x2d, 0x1a, 0x2c, 0x00, 0x17, 0xff, 0xff, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x2c, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x3d, 0x16, 0x0d, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7f, 0x0b, 0x04,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x10, 0xf4, 0x02, 0x01, 0x80, 0xdd,
        0x18, 0x00, 0x50, 0xf2, 0x02, 0x01, 0x01, 0x01, 0x00, 0x03, 0xa4, 0x00, 0x00, 0x27, 0xa4,
        0x00, 0x00, 0x42, 0x43, 0x5e, 0x00, 0x62, 0x32, 0x2f, 0x00, 0x4c, 0x10, 0x06, 0x00, 0x01,
        0x00, 0x00, 0x00, 0x00, 0x00, 0xb9, 0xdb, 0x78, 0xf7, 0x68, 0xa5, 0x3b, 0x42,
    ];
    let bigtk = RsnBigtk::new(BigtkKeyId::Six, BipPacketNumber::ZERO, &KEY);
    let proves = |frame: &[u8]| {
        let verified = BipReceiver::new(&bigtk).verify(&mut SoftwareAes128, frame);
        verified.is_ok()
    };
    assert!(proves(&BEACON));
    assert_ne!(BEACON[24..32], [0; 8], "it has a Timestamp");
    for octet in 24..BEACON.len() {
        let mut changed = BEACON;
        changed[octet] ^= 1;
        assert_eq!(proves(&changed), octet < 32, "octet {octet}");
    }
}
