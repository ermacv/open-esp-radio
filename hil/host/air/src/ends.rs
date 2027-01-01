//! What an access point told of an end, and when.

use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// The octets of a management frame's header (IEEE Std 802.11-2024, 9.3.3.1).
const HEADER: usize = 24;

/// A Deauthentication that nothing sealed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ended {
    /// When it was heard, by the listener's clock.
    pub at: Duration,
    pub to: Eui48,
    /// Its Reason Code (9.4.1.7).
    pub reason: u16,
}

/// The Deauthentications of `access_point` in the capture `octets` that went in the clear, in their order, each as often as it
/// was heard.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn open_ends(octets: &[u8], access_point: Eui48) -> Result<Vec<Ended>, Refusal> {
    let mut ends = Vec::new();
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
        if addresses.transmitter() != Some(access_point)
            || control.kind() != FrameType::Management
            || control.management_subtype() != ManagementSubtype::Deauthentication
            || control.protected()
        {
            continue;
        }
        if let Some(reason) = received.frame.get(HEADER..).and_then(<[u8]>::first_chunk) {
            ends.push(Ended {
                at: record.at,
                to: addresses.receiver(),
                reason: u16::from_le_bytes(*reason),
            });
        }
    }
    Ok(ends)
}
