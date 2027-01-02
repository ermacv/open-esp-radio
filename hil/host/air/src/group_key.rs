//! Under which of its group's keys an access point sends.

use std::time::Duration;

use oer_protocols_ieee802_wire::{Eui48, IndividualAddress};
use oer_protocols_ieee80211_wire::ccmp::CcmpHeader;
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// A data frame's header before its CCMP header (IEEE Std 802.11-2024, 9.3.2.1): three addresses, and QoS Control where its
/// subtype has it.
const HEADER: usize = 24;
const QOS: u8 = 0x80;
const QOS_CONTROL: usize = 2;

/// Frames to the group one behind the other under keys of one Key ID.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub struct UnderAKey {
    pub key_id: u8,
    pub frames: u32,
    /// The first and the last of them, by the listener's clock.
    pub first: Duration,
    pub last: Duration,
}

/// The data that `access_point` sent to a group in the capture `octets`, by the Key IDs as they followed each other.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn group_keys(octets: &[u8], access_point: Eui48) -> Result<Vec<UnderAKey>, Refusal> {
    let mut under: Vec<UnderAKey> = Vec::new();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let Ok(addresses) = AddressFields::parse(received.frame) else {
            continue;
        };
        let control = addresses.control();
        if control.kind() != FrameType::Data
            || !control.protected()
            || addresses.transmitter() != Some(access_point)
            || IndividualAddress::new(addresses.receiver()).is_some()
        {
            continue;
        }
        let qos = received.frame.first().is_some_and(|first| first & QOS != 0);
        let header = HEADER.saturating_add(if qos { QOS_CONTROL } else { 0 });
        let sealed = received.frame.get(header..).and_then(<[u8]>::first_chunk);
        let Some(Ok(sealed)) = sealed.map(|sealed| CcmpHeader::parse(*sealed)) else {
            continue;
        };
        let key_id = sealed.key_id().value();
        match under.last_mut().filter(|last| last.key_id == key_id) {
            Some(last) => {
                last.frames = last.frames.saturating_add(1);
                last.last = record.at;
            }
            None => under.push(UnderAKey {
                key_id,
                frames: 1,
                first: record.at,
                last: record.at,
            }),
        }
    }
    Ok(under)
}
