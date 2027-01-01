//! How late an access point's beacons went.

use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// The octets of a beacon's header, and of a time unit's microseconds (IEEE Std 802.11-2024, 9.3.3.2, 3.1).
const HEADER: usize = 24;
const TIME_UNIT: u64 = 1_024;

/// How far behind its target beacon transmission time each beacon of `access_point` in the capture `octets` went. The beacon says
/// it itself: its Timestamp is the access point's own clock as it goes, which stands at a multiple of the Beacon Interval at each
/// such time (IEEE Std 802.11-2024, 11.1.3.2, 9.4.1.10).
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn beacons_late(octets: &[u8], access_point: Eui48) -> Result<Vec<Duration>, Refusal> {
    let mut late = Vec::new();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let is_one = AddressFields::parse(received.frame).is_ok_and(|addresses| {
            let control = addresses.control();
            addresses.transmitter() == Some(access_point)
                && control.kind() == FrameType::Management
                && control.management_subtype() == ManagementSubtype::Beacon
        });
        if !is_one {
            continue;
        }
        let Some((timestamp, behind)) = received
            .frame
            .get(HEADER..)
            .and_then(<[u8]>::split_first_chunk)
        else {
            continue;
        };
        let Some(interval) = behind.first_chunk() else {
            continue;
        };
        let interval = u64::from(u16::from_le_bytes(*interval)).saturating_mul(TIME_UNIT);
        if let Some(behind) = u64::from_le_bytes(*timestamp).checked_rem(interval) {
            late.push(Duration::from_micros(behind));
        }
    }
    Ok(late)
}
