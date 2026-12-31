//! A network that widens under a link: what its access point sent before the station heard it at that width.

use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::element::{Element, ElementId};
use oer_protocols_ieee80211_wire::frame::{
    AddressFields, ControlSubtype, FrameType, ManagementSubtype,
};
use oer_protocols_ieee80211_wire::phy::{PhyRate, PpduBandwidth};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// Octets of a beacon before its elements: the header, the Timestamp, the Beacon Interval and the Capability Information.
const BEFORE_ELEMENTS: usize = 36;
/// The longest that an answer comes behind the beginning of what it answers (IEEE Std 802.11-2024, Table 9-34).
const ANSWERED: Duration = Duration::from_millis(6);

/// What was heard of it, by the times of the capture, from its first record on. The listener may have missed frames of each
/// kind.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Widening {
    /// How wide the access point's beacons say that the network is, each time that this changed, the first one among them.
    pub says: Vec<(Duration, Wide)>,
    /// The access point's data frames of 40 MHz to the station.
    pub to_station: u64,
    /// Of them, those that went before the first one that the station answered, behind the last word of 40 MHz. One that
    /// went again counts again.
    pub unheard: u64,
    /// When that first answered one went.
    pub heard: Option<Duration>,
    /// When the station's first frame of 40 MHz went behind that word.
    pub from_station: Option<Duration>,
}

/// The secondary channel that an HT Operation element names, or none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wide {
    No,
    Yes,
}

impl Widening {
    /// Of the link of `station` in the capture `octets`, whose beacons are whole: its access point is who its data goes to.
    ///
    /// # Errors
    /// It is no pcap file of radiotap, or it is cut.
    pub fn of(octets: &[u8], station: Eui48) -> Result<Self, Refusal> {
        let mut heard = Self::default();
        let Some(access_point) = access_point(octets, station)? else {
            return Ok(heard);
        };
        let mut begins = None;
        // The frames of 40 MHz that wait for an answer, and when the last of them went.
        let mut waits: Option<Duration> = None;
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
            let control = addresses.control();
            let is_wide = matches!(received.rate, Some(PhyRate::Ht(rate))
                if rate.bandwidth() == PpduBandwidth::Mhz40);
            let (to, by) = (addresses.receiver(), addresses.transmitter());
            match control.kind() {
                FrameType::Management
                    if by == Some(access_point)
                        && control.management_subtype() == ManagementSubtype::Beacon =>
                {
                    if let Some(wide) = secondary(received.frame) {
                        heard.beacon(at, wide);
                    }
                }
                FrameType::Data if by == Some(access_point) && to == station && is_wide => {
                    heard.to_station = heard.to_station.saturating_add(1);
                    if heard.waits_to_be_heard() {
                        heard.unheard = heard.unheard.saturating_add(1);
                        waits = Some(at);
                    }
                }
                FrameType::Data if by == Some(station) && is_wide => {
                    if heard.is_wide() && heard.from_station.is_none() {
                        heard.from_station = Some(at);
                    }
                }
                FrameType::Control if to == access_point => {
                    let answers = matches!(
                        control.control_subtype(),
                        ControlSubtype::Ack | ControlSubtype::BlockAck
                    );
                    if let Some(went) = waits.take()
                        && answers
                        && at.saturating_sub(went) <= ANSWERED
                        && heard.heard.is_none()
                    {
                        heard.heard = Some(went);
                        // The one that it answers was heard.
                        heard.unheard = heard.unheard.saturating_sub(1);
                    }
                }
                _ => {}
            }
        }
        Ok(heard)
    }

    fn is_wide(&self) -> bool {
        matches!(self.says.last(), Some((_, Wide::Yes)))
    }

    fn waits_to_be_heard(&self) -> bool {
        self.is_wide() && self.heard.is_none()
    }

    fn beacon(&mut self, at: Duration, wide: Wide) {
        if self.says.last().map(|(_, said)| *said) != Some(wide) {
            self.says.push((at, wide));
            if wide == Wide::Yes {
                (self.unheard, self.heard, self.from_station) = (0, None, None);
            }
        }
    }
}

/// Who the first data frame of `station` goes to.
fn access_point(octets: &[u8], station: Eui48) -> Result<Option<Eui48>, Refusal> {
    for record in Records::new(octets)? {
        let record = record?;
        let received = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed);
        let frame = received.and_then(|one| AddressFields::parse(one.frame).ok());
        if let Some(addresses) = frame
            && addresses.control().kind() == FrameType::Data
            && addresses.transmitter() == Some(station)
        {
            return Ok(Some(addresses.receiver()));
        }
    }
    Ok(None)
}

/// What the HT Operation element of the beacon `frame` names (IEEE Std 802.11-2024, 9.4.2.55: 1 is above, 3 below).
fn secondary(frame: &[u8]) -> Option<Wide> {
    let mut rest = frame.get(BEFORE_ELEMENTS..)?;
    while let Some((element, behind)) = Element::split(rest) {
        if let (ElementId::HT_OPERATION, [_primary, information, ..]) = (element.id, element.body) {
            return Some(match information & 0b11 {
                1 | 3 => Wide::Yes,
                _ => Wide::No,
            });
        }
        rest = behind;
    }
    None
}
