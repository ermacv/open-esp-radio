//! What a capture heard of a station's joining, before its keys are there.

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::element::{ElementId, ElementIdExtension, Elements};
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};
use oer_protocols_ieee80211_wire::he::HePhyCapabilities;
use oer_protocols_ieee80211_wire::management::{AidField, AssociationId};
use oer_protocols_ieee80211_wire::security::overriding::RsnVariant;
use oer_protocols_ieee80211_wire::security::rsn::{RsnCapabilities, RsnElement};
use oer_protocols_ieee80211_wire::status::StatusCode;

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// LLC and SNAP of EAPOL (IEEE Std 802.1X-2020, 11.1.4; IEEE Std 802-2014, 9).
const EAPOL: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];
/// The octets of an 802.11 header of three addresses, and with a QoS Control field.
const HEADERS: [usize; 2] = [24, 26];
/// The octets before the elements of an Association Request: its header, its capabilities and its listen interval
/// (IEEE Std 802.11-2024, 9.3.3.5).
const ASSOCIATION_REQUEST: usize = HEADERS[0] + 4;
/// The octets before the status of an Association Response: its header and its capabilities (9.3.3.6).
const RESPONSE_STATUS: usize = HEADERS[0] + 2;
/// Those before its identifier.
const RESPONSE_ASSOCIATION: usize = RESPONSE_STATUS + 2;
/// Those of an Association Response: its header, its capabilities, its status and its identifier (9.3.3.6).
const ASSOCIATION_RESPONSE: usize = HEADERS[0] + 6;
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
    /// Those of them that are QoS Data.
    pub eapol_of_a_tid: Ways,
    /// The first three octets of the Extended RSN Capabilities that its last Association Request had in an RSNXE,
    /// those that it had not as zeroes (IEEE Std 802.11-2024, 9.4.2.240); none of a request without one.
    pub asks: Option<[u8; 3]>,
    /// Which element of an access point that overrides its RSN element that request names (Wi-Fi Alliance, WPA3
    /// Specification 4.0, 15.2.2); none of a request that names none.
    #[serde(skip)]
    pub selection: Option<RsnVariant>,
    /// The RSN Capabilities that the RSN element of that request has (IEEE Std 802.11-2024, 9.4.2.23.4); none of a
    /// request without the field.
    #[serde(skip)]
    pub capabilities: Option<RsnCapabilities>,
    /// Its last Association Request, and the last response to it.
    pub request: Option<Request>,
    pub response: Option<Response>,
    /// The identifier that the last response that took it gave it (9.4.1.8).
    pub association: Option<u16>,
    /// Its Association Responses that put it off: refused for now, with a time to come again
    /// (IEEE Std 802.11-2024, 11.3.5.3).
    pub put_off: usize,
}

/// What an Association Request says of HE and of the station's powers, each as its octets lie on the air, and none where
/// the request has no such element.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Request {
    /// The HE-MCS maps of HE Capabilities at 80 MHz and less: what it receives, and what it sends
    /// (IEEE Std 802.11-2024, 9.4.2.247.4).
    pub he_mcs: Option<[u8; 4]>,
    /// Whether HE Capabilities say that the station receives STBC at 80 MHz and less (9.4.2.247.3).
    pub he_stbc: Option<bool>,
    /// Power Capability: the least and the most, in dBm (9.4.2.13).
    pub power: Option<[u8; 2]>,
    /// UL MU Power Capabilities: how far the power at HE-MCS 1 to 11 lies below that at HE-MCS 0, in dB (9.4.2.263).
    pub ul_mu_power: Option<[u8; 11]>,
}

/// The status of a response that takes the station.
const TAKEN: u16 = StatusCode::SUCCESS.value();
/// The status of a response that names a time to come again.
const PUT_OFF: u16 = StatusCode::REFUSED_TEMPORARILY.value();

/// What the response says.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Response {
    pub status: u16,
    /// The Basic HE-MCS And NSS Set of the network's HE Operation (9.4.2.248). An access point may tell it to a
    /// station without HE too.
    pub basic_he: Option<u16>,
}

/// The octets of HE Capabilities before its PHY's field and before its maps, and of HE Operation before its basic set, the identifier's
/// extension first.
const BEFORE_THE_PHY: usize = 1 + 6;
const BEFORE_THE_MAPS: usize = BEFORE_THE_PHY + 11;
const BEFORE_THE_BASIC_SET: usize = 1 + 3 + 1;

fn request(elements: &[u8]) -> Request {
    let mut said = Request::default();
    for element in Elements::new(elements) {
        if element.id == ElementId::POWER_CAPABILITY {
            said.power = element.body.first_chunk().copied();
        }
        let behind = |octets: usize| element.body.get(octets..).unwrap_or_default();
        match ElementIdExtension::read(element.bytes) {
            Some(ElementIdExtension::HE_CAPABILITIES) => {
                said.he_mcs = behind(BEFORE_THE_MAPS).first_chunk().copied();
                said.he_stbc = behind(BEFORE_THE_PHY)
                    .first_chunk()
                    .map(|phy| HePhyCapabilities::from_bytes(*phy).stbc_receive_under_80_mhz());
            }
            Some(ElementIdExtension::UL_MU_POWER_CAPABILITIES) => {
                said.ul_mu_power = behind(1).first_chunk().copied();
            }
            Some(_) | None => {}
        }
    }
    said
}

fn basic_he(elements: &[u8]) -> Option<u16> {
    Elements::new(elements)
        .find(|element| {
            ElementIdExtension::read(element.bytes) == Some(ElementIdExtension::HE_OPERATION)
        })
        .and_then(|element| element.body.get(BEFORE_THE_BASIC_SET..)?.first_chunk())
        .map(|set| u16::from_le_bytes(*set))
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
                heard.request = Some(request(behind(ASSOCIATION_REQUEST)));
                heard.selection = Elements::new(behind(ASSOCIATION_REQUEST))
                    .find_map(|element| RsnVariant::selected(element.bytes));
                heard.capabilities = Elements::new(behind(ASSOCIATION_REQUEST))
                    .find(|element| element.id == ElementId::RSN)
                    .and_then(|element| RsnElement::parse(element.bytes).ok()?.capabilities());
                heard.asks = Elements::new(behind(ASSOCIATION_REQUEST))
                    .find(|element| element.id == ElementId::RSNX)
                    .map(|element| {
                        let mut octets = element.body.iter().copied();
                        core::array::from_fn(|_| octets.next().unwrap_or(0))
                    });
            }
            FrameType::Management
                if control.management_subtype() == ManagementSubtype::AssociationResponse
                    && addresses.receiver() == station =>
            {
                heard.response = behind(RESPONSE_STATUS)
                    .first_chunk()
                    .map(|status| Response {
                        status: u16::from_le_bytes(*status),
                        basic_he: basic_he(behind(ASSOCIATION_RESPONSE)),
                    });
                if heard.response.is_some_and(|said| said.status == TAKEN) {
                    heard.association = behind(RESPONSE_ASSOCIATION)
                        .first_chunk()
                        .and_then(|field| AssociationId::from_field(AidField::from_bytes(*field)))
                        .map(AssociationId::value);
                }
                if heard.response.is_some_and(|said| said.status == PUT_OFF) {
                    heard.put_off = heard.put_off.saturating_add(1);
                }
            }
            FrameType::Data
                if !control.protected()
                    && HEADERS
                        .iter()
                        .any(|&header| behind(header).starts_with(&EAPOL)) =>
            {
                way(&mut heard.eapol);
                if control.qos() {
                    way(&mut heard.eapol_of_a_tid);
                }
            }
            _ => {}
        }
    }
    Ok(heard)
}
