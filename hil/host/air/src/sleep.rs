//! When a station slept beside its access point, and what was sent to it.

use std::num::NonZeroU64;
use std::time::Duration;

use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{AddressFields, ControlSubtype, FrameType, MacHeader};

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs};

/// The octets of an FCS, which a listener may leave out.
const FCS: u32 = 4;

/// What a station said of its sleep, by the Power Management subfield of its data frames (IEEE Std 802.11-2024, 9.2.4.1.7),
/// and the data to it. The listener may have missed frames of each kind, a change of the mode among them.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Sleep {
    /// How often it went to sleep, how long it slept in all, and the longest time of it.
    pub naps: u32,
    pub asleep: Duration,
    pub longest: Duration,
    /// From the first frame of the capture to the last.
    pub heard: Duration,
    /// Its PS-Polls.
    pub polls: u32,
    /// The data frames to it, each once, and those of them that went while it was in power save mode.
    pub to_it: u32,
    pub to_it_asleep: u32,
    /// Those of them, asleep or not, that carry an A-MSDU.
    pub packed: u32,
    /// When each came, from the first frame of the capture on, and the octets of its MPDU.
    #[serde(skip)]
    pub came: Vec<(Duration, u32)>,
}

impl Sleep {
    /// Of `station` in the capture `octets`.
    ///
    /// # Errors
    /// It is no pcap file of radiotap, or it is cut.
    pub fn of(octets: &[u8], station: Eui48) -> Result<Self, Refusal> {
        let mut slept = Self::default();
        let mut begins = None;
        // Since when it sleeps.
        let mut since: Option<Duration> = None;
        for record in Records::new(octets)? {
            let record = record?;
            let at = record.at.saturating_sub(*begins.get_or_insert(record.at));
            slept.heard = slept.heard.max(at);
            let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
            else {
                continue;
            };
            let Ok(addresses) = AddressFields::parse(received.frame) else {
                continue;
            };
            let control = addresses.control();
            let of_it = addresses.transmitter() == Some(station);
            match control.kind() {
                FrameType::Data if of_it => match (since, control.power_management()) {
                    (None, true) => {
                        slept.naps = slept.naps.saturating_add(1);
                        since = Some(at);
                    }
                    (Some(from), false) => {
                        slept.wakes(at.saturating_sub(from));
                        since = None;
                    }
                    (None, false) | (Some(_), true) => {}
                },
                FrameType::Control
                    if of_it && control.control_subtype() == ControlSubtype::PsPoll =>
                {
                    slept.polls = slept.polls.saturating_add(1);
                }
                FrameType::Data if addresses.receiver() == station && !control.retry() => {
                    let Some(header) = MacHeader::decode(received.frame)
                        .filter(|header| header.control().carries_msdu())
                    else {
                        continue;
                    };
                    slept.to_it = slept.to_it.saturating_add(1);
                    if since.is_some() {
                        slept.to_it_asleep = slept.to_it_asleep.saturating_add(1);
                    }
                    if header.qos().is_some_and(|qos| qos.amsdu()) {
                        slept.packed = slept.packed.saturating_add(1);
                    }
                    let kept = record.length.saturating_sub(received.header.into());
                    let octets = match received.fcs {
                        Fcs::Absent => kept.saturating_add(FCS),
                        Fcs::Present | Fcs::Failed => kept,
                    };
                    slept.came.push((at, octets));
                }
                _ => {}
            }
        }
        if let Some(from) = since {
            slept.wakes(slept.heard.saturating_sub(from));
        }
        Ok(slept)
    }

    fn wakes(&mut self, behind: Duration) {
        self.asleep = self.asleep.saturating_add(behind);
        self.longest = self.longest.max(behind);
    }
}

/// How far each of `times` lies behind a beat of `period`: of frames that were made one each period, how long each waited, where
/// none waited for a whole one. When the beat is nobody says: it is the one by which they waited the least in all.
pub fn behind_the_beat(times: &[Duration], period: Duration) -> Vec<Duration> {
    let Some(period) = u64::try_from(period.as_micros())
        .ok()
        .and_then(NonZeroU64::new)
    else {
        return Vec::new();
    };
    let places = times
        .iter()
        .map(|at| u64::try_from(at.as_micros()).unwrap_or(u64::MAX) % period)
        .collect::<Vec<_>>();
    let behind = |beat: u64, at: u64| at.saturating_add(period.get()).saturating_sub(beat) % period;
    let beat = places
        .iter()
        .copied()
        .min_by_key(|beat| {
            places
                .iter()
                .fold(0_u64, |all, at| all.saturating_add(behind(*beat, *at)))
        })
        .unwrap_or(0);
    places
        .into_iter()
        .map(|at| Duration::from_micros(behind(beat, at)))
        .collect()
}
