//! What a station does for the networks that overlap its own: how often it left its channel, and what it told its access
//! point (IEEE Std 802.11-2024, 11.15.5 and 11.15.12).

use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::coexistence::Coexistence;
use oer_protocols_ieee80211_wire::element::{Element, ElementId};
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType, ManagementSubtype};

use oer_protocols_ieee80211_wire::phy::{PhyRate, PpduBandwidth};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// A frame of a management header without HT Control has so many octets before its body.
const HEADER: usize = 24;
/// Two frames that say that the station sleeps, so near each other, are one word that went again: it is away for longer.
const ONE_WORD: Duration = Duration::from_millis(20);

/// A report of the networks that stand against 40 MHz.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Report {
    pub at: Duration,
    /// The channels that it names, of whatever operating class, as they stand in it (9.4.2.56).
    pub channels: Vec<u8>,
}

/// What was heard of one station. The listener may have missed a frame: an absence fewer, and none more.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Overlap {
    /// When the station said that it sleeps and then went, from the capture's first record on.
    pub absences: Vec<Duration>,
    /// Its 20/40 BSS Coexistence Management frames.
    pub reports: Vec<Report>,
    /// Its frames that were heard, of whatever kind and rate.
    pub frames: u64,
    /// When those of 40 MHz among them went.
    pub wide: Vec<Duration>,
}

/// The channels that the Action field `body` names.
fn channels(body: &[u8]) -> Vec<u8> {
    let mut named = Vec::new();
    // Behind the category and the action.
    let mut rest = body.get(2..).unwrap_or_default();
    while let Some((element, behind)) = Element::split(rest) {
        if let (ElementId::INTOLERANT_CHANNEL_REPORT, [_class, list @ ..]) =
            (element.id, element.body)
        {
            named.extend_from_slice(list);
        }
        rest = behind;
    }
    named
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
            heard.frames = heard.frames.saturating_add(1);
            if let Some(PhyRate::Ht(rate)) = received.rate
                && rate.bandwidth() == PpduBandwidth::Mhz40
            {
                heard.wide.push(at);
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
                        let channels = channels(body);
                        heard.reports.push(Report { at, channels });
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
