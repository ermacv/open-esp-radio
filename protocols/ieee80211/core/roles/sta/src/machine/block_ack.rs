//! The Block Ack Actions of the station's own transmit agreements: whether its association admits
//! them, and an open one's admission. Those of a receive agreement are the data engine's.
use super::{Bssid, Management, OwnAddress};
use oer_protocols_ieee80211_wire::block_ack::frame::{BlockAckAction, parse_block_ack_action};

/// Whether an association admits Block Ack agreements: a QoS association
/// of an HT or HE format does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockAckAdmission {
    Admitted,
    Refused,
}

/// Whether the connected station has room to send now: no control
/// transmission of its own is out, and it is home, awake and keyed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SendRoom {
    Free,
    Blocked,
}

/// The Block Ack Action of an open frame of the access point at `bssid` to the station alone.
pub(super) fn unprotected_action(
    management: Management<'_>,
    local: OwnAddress,
    bssid: Bssid,
) -> Option<BlockAckAction> {
    let header = management.header();
    let control = header.control();
    if management.subtype() != oer_protocols_ieee80211_wire::frame::ManagementSubtype::Action
        || control.protected()
        || control.ds() != 0
        || control.more_fragments()
        || header.sequence_control().fragment() != 0
        || header.ht_control().is_some()
        || header.receiver() != local.get()
        || header.transmitter() != bssid.get()
        || header.address3() != bssid.get()
    {
        return None;
    }
    parse_block_ack_action(header.body())
}
