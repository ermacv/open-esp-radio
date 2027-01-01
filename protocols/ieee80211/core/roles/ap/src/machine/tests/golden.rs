//! The association response's octets as recorded before the writer was typed. The elements stand in
//! their table's order, their octets as recorded. The record has no Supported Operating Classes
//! element, which stands before the HT ones, and no Extended Capabilities, which stand behind them: the
//! test puts them there.

use super::*;
use oer_protocols_ieee80211_wire::ap::{ApAssociationKind, WmmInformation};

/// The reassociation's acceptance under the identifier 3, on the 40 MHz
/// channel 6 of the WPA2 network.
#[rustfmt::skip]
const ACCEPTED: [u8; 127] = [
    0x30, 0x00, 0x00, 0x00, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x02, 0x02, 0x02, 0x02, 0x02, 0x02,
    0x02, 0x02, 0x02, 0x02, 0x02, 0x02, 0x90, 0x00, 0x31, 0x04, 0x00, 0x00, 0x03, 0xc0, 0x01, 0x08,
    0x8b, 0x96, 0x82, 0x84, 0x0c, 0x18, 0x30, 0x60, 0x32, 0x04, 0x6c, 0x12, 0x24, 0x48, 0x2a, 0x01,
    0x00, 0x2d, 0x1a, 0x6e, 0x10, 0x03, 0xff, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x3d, 0x16, 0x06,
    0x05, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0xdd, 0x18, 0x00, 0x50, 0xf2, 0x02, 0x01, 0x01, 0x04, 0x00, 0x03,
    0xa4, 0x00, 0x00, 0x23, 0xa4, 0x00, 0x00, 0x43, 0xa4, 0x00, 0x00, 0x63, 0xa4, 0x00, 0x00,
];

const ACCESS_POINT: Eui48 = Eui48::new([2; 6]);
const PEER: Eui48 = Eui48::new([4; 6]);

fn seq(number: u16) -> SequenceNumber {
    SequenceNumber::new(number).unwrap()
}

fn channel(number: u8, width: ChannelWidth) -> ApChannel {
    let channel = oer_protocols_ieee80211_wire::channel::Channel::ghz2_4(number, width).unwrap();
    ApChannel::new(channel, &ADVERTISEMENT).unwrap()
}

#[test]
fn the_association_response_is_the_recorded_one() {
    let written = |security, answer| {
        let mut frame = [0; AP_FRAME_CAPACITY];
        ApAssociationResponse {
            he: None,
            advertisement: &ADVERTISEMENT,
            access_point: ACCESS_POINT,
            peer: PEER,
            asked: ApAssociationAsked {
                kind: ApAssociationKind::Reassociation,
                wmm: WmmInformation::Present,
            },
            answer,
            sequence: seq(9),
            channel: channel(6, ChannelWidth::Mhz40Above).get(),
            country: &COUNTRY,
            peer_ht: None,
            security,
            elements: oer_protocols_ieee80211_wire::security::BssSecurityElements::OPEN,
            protection: ApBssProtection::default(),
        }
        .write(&mut frame)
        .prefix(&frame)
        .to_vec()
    };
    let accepted = ApAssociationAnswer::Accepted(AssociationId::new(3).unwrap());
    // On a channel of the class 83, of a network that can be in the class 81.
    let with_the_new = |recorded: [u8; 127]| {
        let (before, ht) = recorded.split_at(49);
        let (ht, wmm) = ht.split_at(28 + 24);
        [before, &[59, 2, 83, 81], ht, &[127, 1, 4], wmm].concat()
    };
    assert_eq!(
        written(LinkProtection::Ccmp, accepted),
        with_the_new(ACCEPTED)
    );
    // An open network's differs in Privacy alone, a refusal in its status and
    // identifier.
    let mut open = ACCEPTED;
    open[24] &= !0x10;
    assert_eq!(written(LinkProtection::Open, accepted), with_the_new(open));
    let mut refused = ACCEPTED;
    refused[26..30].copy_from_slice(&[18, 0, 0, 0]);
    let answer =
        ApAssociationAnswer::Refused(ApAssociationRefusal::Status(StatusCode::DENIED_RATES));
    assert_eq!(written(LinkProtection::Ccmp, answer), with_the_new(refused));
}
