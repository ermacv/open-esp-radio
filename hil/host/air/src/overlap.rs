//! What a station does for the networks that overlap its own: how often it left its channel, and what it told its access
//! point (IEEE Std 802.11-2024, 11.15.5 and 11.15.12).

use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::coexistence::Coexistence;
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// A frame of a management header without HT Control has so many octets before its body.
const HEADER: usize = 24;
/// Two frames that say that the station sleeps, so near each other, are one word that went again: it is away for longer.
const ONE_WORD: Duration = Duration::from_millis(20);

/// What was heard of one station. The listener may have missed a frame: an absence fewer, and none more.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Overlap {
    /// When the station said that it sleeps and then went, from the capture's first record on.
    pub absences: Vec<Duration>,
    /// Its 20/40 BSS Coexistence Management frames, the Action field of each and when it went.
    pub reports: Vec<(Duration, Vec<u8>)>,
}

impl Overlap {
    /// Of `station` in the capture `octets`.
    ///
    /// # Errors
    /// It is no pcap file of radiotap, or it is cut.
    pub fn of(octets: &[u8], station: Eui48) -> Result<Self, Refusal> {
        let mut heard = Self::default();
        let mut begins = None;
        for record in Records::new(octets)? {
            let record = record?;
            let from = *begins.get_or_insert(record.at);
            let at = record.at.saturating_sub(from);
            let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
            else {
                continue;
            };
            let Ok(addresses) = AddressFields::parse(received.frame) else {
                continue;
            };
            if addresses.transmitter() != Some(station) {
                continue;
            }
            let control = addresses.control();
            match control.kind() {
                FrameType::Data if control.power_management() => {
                    let again = heard
                        .absences
                        .last()
                        .is_some_and(|last| at.saturating_sub(*last) < ONE_WORD);
                    if !again {
                        heard.absences.push(at);
                    }
                }
                FrameType::Management
                    if control.management_subtype() == ManagementSubtype::Action
                        && !control.protected()
                        && !control.retry() =>
                {
                    let body = received.frame.get(HEADER..).unwrap_or_default();
                    let end = body.len().saturating_sub(match received.fcs {
                        Fcs::Present | Fcs::Failed => 4,
                        Fcs::Absent => 0,
                    });
                    let body = body.get(..end).unwrap_or_default();
                    if Coexistence::parse_action(body).is_some() {
                        heard.reports.push((at, body.to_vec()));
                    }
                }
                _ => {}
            }
        }
        Ok(heard)
    }

    /// The least time from the beginning of one absence to that of the next; none of fewer than two.
    pub fn pace(&self) -> Option<Duration> {
        self.absences
            .windows(2)
            .filter_map(|two| match two {
                [one, next] => next.checked_sub(*one),
                _ => None,
            })
            .min()
    }
}
