//! What a frame is, by which the tool names it: "the access point's second Message 3". A number would be another frame's in the
//! next run, for the computer's time is in each.

use core::fmt;

use oer_protocols_ieee80211_core_security_rsn::{EapolKeyFrame, EapolKeyMessage};
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};
use serde::{Deserialize, Serialize};

/// Which of the two sides sent it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Side {
    Ours,
    Theirs,
    /// Of the client beside the first: what it sends, and what is sent to it.
    Second,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Kind {
    Beacon,
    /// A request or a response for who looks for a network.
    Probe,
    Authentication,
    AssociationRequest,
    AssociationResponse,
    Message1,
    Message2,
    Message3,
    Message4,
    GroupMessage1,
    GroupMessage2,
    Disassociation,
    Deauthentication,
    SaQueryRequest,
    SaQueryResponse,
    Action,
    /// A client asks for a new key.
    KeyRequest,
    /// The data of the networks behind, and what carries none.
    Data,
    Other,
}

impl Kind {
    /// Whether the frame is of an exchange: those are disturbed, one at a time.
    pub const fn is_of_an_exchange(self) -> bool {
        !matches!(self, Self::Beacon | Self::Probe | Self::Data | Self::Other)
    }
}

/// A frame by its sender, its kind and the how manieth of that kind it is, from one on.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Name {
    pub side: Side,
    pub kind: Kind,
    pub nth: u32,
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {:?} #{}", self.side, self.kind, self.nth)
    }
}

/// LLC and SNAP before EAPOL.
const EAPOL: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];

/// Where the body of a frame begins, its CCMP header behind it.
pub fn body_at(frame: &[u8]) -> Option<usize> {
    const HEADER: usize = 24;
    const QOS_CONTROL: usize = 2;
    const CCMP: usize = 8;
    let control = AddressFields::parse(frame).ok()?.control();
    let qos = control.kind() == FrameType::Data && frame.first()? & 0x80 != 0;
    let mut at: usize = HEADER;
    if qos {
        at = at.saturating_add(QOS_CONTROL);
    }
    if control.protected() {
        at = at.saturating_add(CCMP);
    }
    Some(at)
}

/// What `frame` is, whose body is in the clear.
pub fn kind_of(frame: &[u8]) -> Kind {
    let Ok(addresses) = AddressFields::parse(frame) else {
        return Kind::Other;
    };
    let control = addresses.control();
    match control.kind() {
        FrameType::Management => match control.management_subtype() {
            ManagementSubtype::Beacon => Kind::Beacon,
            ManagementSubtype::ProbeRequest | ManagementSubtype::ProbeResponse => Kind::Probe,
            ManagementSubtype::Authentication => Kind::Authentication,
            ManagementSubtype::AssociationRequest | ManagementSubtype::ReassociationRequest => {
                Kind::AssociationRequest
            }
            ManagementSubtype::AssociationResponse | ManagementSubtype::ReassociationResponse => {
                Kind::AssociationResponse
            }
            ManagementSubtype::Disassociation => Kind::Disassociation,
            ManagementSubtype::Deauthentication => Kind::Deauthentication,
            ManagementSubtype::Action => {
                // IEEE Std 802.11-2024, 9.6.9: the category, and the action.
                let body = body_at(frame).and_then(|at| frame.get(at..)?.first_chunk());
                match body {
                    Some([8, 0]) => Kind::SaQueryRequest,
                    Some([8, 1]) => Kind::SaQueryResponse,
                    _ => Kind::Action,
                }
            }
            _ => Kind::Other,
        },
        FrameType::Data => {
            let body = body_at(frame).and_then(|at| frame.get(at..));
            let Some(body) = body.filter(|body| !body.is_empty()) else {
                return Kind::Other;
            };
            let Some(message) = body.strip_prefix(&EAPOL) else {
                return Kind::Data;
            };
            let message = EapolKeyFrame::parse(message);
            if message.is_ok_and(|message| message.key_info().request()) {
                return Kind::KeyRequest;
            }
            match message.map(EapolKeyFrame::message) {
                Ok(EapolKeyMessage::PairwiseMessage1) => Kind::Message1,
                Ok(EapolKeyMessage::PairwiseMessage2) => Kind::Message2,
                Ok(EapolKeyMessage::PairwiseMessage3) => Kind::Message3,
                Ok(EapolKeyMessage::PairwiseMessage4) => Kind::Message4,
                Ok(EapolKeyMessage::GroupMessage1) => Kind::GroupMessage1,
                Ok(EapolKeyMessage::GroupMessage2) => Kind::GroupMessage2,
                Ok(_) | Err(_) => Kind::Other,
            }
        }
        FrameType::Control | FrameType::Extension => Kind::Other,
    }
}

/// The names that were given so far.
#[derive(Default)]
pub struct Names(Vec<Name>);

impl Names {
    /// The name of the next frame of `side`, of this `kind`.
    pub fn next(&mut self, side: Side, kind: Kind) -> Name {
        if let Some(name) = self
            .0
            .iter_mut()
            .find(|name| (name.side, name.kind) == (side, kind))
        {
            name.nth = name.nth.saturating_add(1);
            return *name;
        }
        let name = Name { side, kind, nth: 1 };
        self.0.push(name);
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oer_protocols_ieee80211_wire::eapol::ReplayCounter;

    fn frame(control: [u8; 2], body: &[u8]) -> Vec<u8> {
        let mut frame = [&control[..], &[0; 22]].concat();
        frame.extend(body);
        frame
    }

    /// A message of EAPOL is known in the open and under a key, with QoS and without, and counted by its sender.
    #[test]
    fn a_message_is_named_wherever_it_lies() {
        // Message 1: its key information says pairwise and acknowledge, and no MIC.
        let mut message = vec![2, 3, 0, 95, 2, 0x00, 0x8a, 0, 16];
        message.extend(ReplayCounter::new(1).get().to_be_bytes());
        message.extend([7; 32]);
        message.resize(4 + 95, 0);
        let eapol = [&EAPOL[..], &message].concat();
        assert_eq!(kind_of(&frame([0x08, 2], &eapol)), Kind::Message1);
        let with_qos = [&[6, 0][..], &eapol].concat();
        assert_eq!(kind_of(&frame([0x88, 2], &with_qos)), Kind::Message1);
        let sealed = [&[0; 8][..], &eapol].concat();
        assert_eq!(kind_of(&frame([0x08, 0x42], &sealed)), Kind::Message1);
        assert_eq!(kind_of(&frame([0x08, 2], &[1; 20])), Kind::Data);
        // A Null has no body.
        assert_eq!(kind_of(&frame([0x48, 1], &[])), Kind::Other);
        assert_eq!(kind_of(&frame([0xc0, 0], &[3, 0])), Kind::Deauthentication);
        let mut names = Names::default();
        let named =
            [Side::Ours, Side::Theirs, Side::Ours].map(|side| names.next(side, Kind::Message1).nth);
        assert_eq!(named, [1, 1, 2]);
    }
}
