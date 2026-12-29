//! What a capture heard of a station's joining, before its keys are there.

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::element::{ElementId, Elements};
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// LLC and SNAP of EAPOL (IEEE Std 802.1X-2020, 11.1.4; IEEE Std 802-2014, 9).
const EAPOL: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];
/// The octets of an 802.11 header of three addresses, and with a QoS Control field.
const HEADERS: [usize; 2] = [24, 26];
/// The octets before the elements of an Association Request: its header, its capabilities and its listen interval
/// (IEEE Std 802.11-2024, 9.3.3.5).
const ASSOCIATION_REQUEST: usize = HEADERS[0] + 4;
/// SAE's Authentication Algorithm Number (IEEE Std 802.11-2024, 9.4.1.1).
const SAE: [u8; 2] = 3_u16.to_le_bytes();

/// Frames of one kind heard, each way. A frame that was sent again counts again.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Ways {
    pub from_station: u32,
    pub to_station: u32,
}

/// The frames of the joinings of one station. That one is missing here refutes nothing: the listener may
/// have missed it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Joining {
    /// Authentications of SAE, and those of every other algorithm.
    pub sae: Ways,
    pub open: Ways,
    /// EAPOL in the open: Messages 1 to 4 of the first handshake.
    pub eapol: Ways,
    /// The first three octets of the Extended RSN Capabilities that its last Association Request had in an RSNXE,
    /// those that it had not as zeroes (IEEE Std 802.11-2024, 9.4.2.240); none of a request without one.
    pub asks: Option<[u8; 3]>,
}

/// The joinings of `station` in the capture `octets`.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn joining(octets: &[u8], station: Eui48) -> Result<Joining, Refusal> {
    let mut heard = Joining::default();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let Ok(addresses) = AddressFields::parse(received.frame) else {
            continue;
        };
        let way = if addresses.transmitter() == Some(station) {
            |ways: &mut Ways| ways.from_station = ways.from_station.saturating_add(1)
        } else if addresses.receiver() == station {
            |ways: &mut Ways| ways.to_station = ways.to_station.saturating_add(1)
        } else {
            continue;
        };
        let control = addresses.control();
        let behind = |header: usize| received.frame.get(header..).unwrap_or_default();
        match control.kind() {
            FrameType::Management
                if control.management_subtype() == ManagementSubtype::Authentication =>
            {
                way(match behind(HEADERS[0]).starts_with(&SAE) {
                    true => &mut heard.sae,
                    false => &mut heard.open,
                });
            }
            FrameType::Management
                if control.management_subtype() == ManagementSubtype::AssociationRequest
                    && addresses.transmitter() == Some(station) =>
            {
                heard.asks = Elements::new(behind(ASSOCIATION_REQUEST))
                    .find(|element| element.id == ElementId::RSNX)
                    .map(|element| {
                        let mut octets = element.body.iter().copied();
                        core::array::from_fn(|_| octets.next().unwrap_or(0))
                    });
            }
            FrameType::Data
                if !control.protected()
                    && HEADERS
                        .iter()
                        .any(|&header| behind(header).starts_with(&EAPOL)) =>
            {
                way(&mut heard.eapol);
            }
            _ => {}
        }
    }
    Ok(heard)
}
