//! The frames between a station and its access point as a capture has them, one by one: what went, and what stayed without
//! an acknowledgement.

use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{
    AddressFields, ControlSubtype, FrameType, ManagementSubtype,
};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// LLC and SNAP of EAPOL (IEEE Std 802.1X-2020, 11.1.4; IEEE Std 802-2014, 9).
const EAPOL: [u8; 8] = [0xaa, 0xaa, 3, 0, 0, 0, 0x88, 0x8e];
/// The octets of an 802.11 header of three addresses, and with a QoS Control field.
const HEADER: usize = 24;
const QOS: usize = 26;
/// The Category of an SA Query's Action frame (IEEE Std 802.11-2024, 9.4.1.11).
const SA_QUERY: u8 = 8;
/// What a frame of the two is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub enum Step {
    /// Its algorithm, its transaction and its status (9.3.3.11).
    Authentication {
        algorithm: u16,
        transaction: u16,
        status: u16,
    },
    AssociationRequest,
    /// Its status (9.3.3.6).
    AssociationResponse {
        status: u16,
    },
    /// Its reason (9.3.3.1, 9.3.3.12).
    Deauthentication {
        reason: u16,
    },
    Disassociation {
        reason: u16,
    },
    /// An Action frame in the open of this Category: an SA Query among them.
    Action {
        category: u8,
    },
    /// An EAPOL-Key frame in the open, by its Key Information (12.7.2).
    Eapol {
        information: u16,
    },
    /// A frame that is sealed: of data, or of management.
    Sealed {
        data: bool,
        octets: u32,
    },
    /// Data in the open that is no EAPOL, a frame without a body among it.
    Open,
}

impl Step {
    /// Message 1 asks for an answer and has no MIC (12.7.2, 12.7.6.2): of the Key Information the bits 7 and 8.
    #[must_use]
    pub const fn is_message_1(self) -> bool {
        matches!(self, Self::Eapol { information } if information & 0x0180 == 0x0080)
    }

    /// An SA Query's, its request or its response.
    #[must_use]
    pub const fn is_sa_query(self) -> bool {
        matches!(self, Self::Action { category: SA_QUERY })
    }
}

/// A frame of the two.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub struct Heard {
    /// Behind the capture's first record.
    pub at: Duration,
    /// Whether the station sent it.
    pub from_station: bool,
    pub step: Step,
    pub sequence: u16,
    pub retry: bool,
    /// The next record is an ACK or a BlockAck to who sent it: of an aggregate its last frame has it. One that is not here may
    /// have been missed.
    pub answered: bool,
}

/// Each frame that `station` sent to one receiver or that was sent to it, in the order of the capture `octets`, without those
/// that came damaged: of a station, its access point's.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn between(octets: &[u8], station: Eui48) -> Result<Vec<Heard>, Refusal> {
    let mut heard: Vec<Heard> = Vec::new();
    let mut first = None;
    // Who sent the record before, where that is one of them: an answer is the next on the air.
    let mut sender = None;
    for record in Records::new(octets)? {
        let record = record?;
        let begun = first.unwrap_or(record.at);
        first = Some(begun);
        let at = record.at.saturating_sub(begun);
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let Ok(addresses) = AddressFields::parse(received.frame) else {
            continue;
        };
        let control = addresses.control();
        let before = core::mem::take(&mut sender);
        if control.kind() == FrameType::Control {
            let answers = matches!(
                control.control_subtype(),
                ControlSubtype::Ack | ControlSubtype::BlockAck
            );
            if answers
                && before == Some(addresses.receiver())
                && let Some(last) = heard.last_mut()
            {
                last.answered = true;
            }
            continue;
        }
        let (Some(from), to) = (addresses.transmitter(), addresses.receiver()) else {
            continue;
        };
        let from_station = from == station;
        if to.octets()[0] & 1 == 1 || (!from_station && to != station) {
            continue;
        }
        let word = |at: usize| {
            received
                .frame
                .get(at..)
                .and_then(<[u8]>::first_chunk)
                .map_or(0, |word| u16::from_le_bytes(*word))
        };
        let step = if control.protected() {
            Some(Step::Sealed {
                data: control.kind() == FrameType::Data,
                octets: record.length.saturating_sub(received.header.into()),
            })
        } else {
            match control.kind() {
                FrameType::Management => match control.management_subtype() {
                    ManagementSubtype::Authentication => Some(Step::Authentication {
                        algorithm: word(HEADER),
                        transaction: word(const { HEADER + 2 }),
                        status: word(const { HEADER + 4 }),
                    }),
                    ManagementSubtype::AssociationRequest
                    | ManagementSubtype::ReassociationRequest => Some(Step::AssociationRequest),
                    ManagementSubtype::AssociationResponse
                    | ManagementSubtype::ReassociationResponse => Some(Step::AssociationResponse {
                        status: word(const { HEADER + 2 }),
                    }),
                    ManagementSubtype::Deauthentication => Some(Step::Deauthentication {
                        reason: word(HEADER),
                    }),
                    ManagementSubtype::Disassociation => Some(Step::Disassociation {
                        reason: word(HEADER),
                    }),
                    ManagementSubtype::Action => Some(Step::Action {
                        category: received.frame.get(HEADER).copied().unwrap_or(0),
                    }),
                    _ => None,
                },
                _ => {
                    let body = if control.qos() { QOS } else { HEADER };
                    let behind = received.frame.get(body..).unwrap_or_default();
                    Some(match behind.strip_prefix(&EAPOL) {
                        // Behind the version, the type, the length and the descriptor's type.
                        Some(key) => Step::Eapol {
                            information: key
                                .get(5..)
                                .and_then(<[u8]>::first_chunk)
                                .map_or(0, |word| u16::from_be_bytes(*word)),
                        },
                        None => Step::Open,
                    })
                }
            }
        };
        if let Some(step) = step {
            sender = Some(from);
            heard.push(Heard {
                at,
                from_station,
                step,
                sequence: addresses
                    .sequence_control()
                    .map_or(0, |control| control.sequence().get()),
                retry: control.retry(),
                answered: false,
            });
        }
    }
    Ok(heard)
}
