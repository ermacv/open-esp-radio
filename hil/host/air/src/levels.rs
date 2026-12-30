//! At what level and by which rates the data frames to one receiver were heard, and the frames of one sender.

use std::collections::BTreeMap;

use oer_portable_values_power::Dbm;
use oer_protocols_ieee802_wire::Eui48;
use oer_protocols_ieee80211_wire::frame::{AddressFields, FrameType};
use oer_protocols_ieee80211_wire::phy::PhyRate;

use crate::pcap::{Records, Refusal};
use crate::radiotap::{self, Fcs, HePpdu};

/// The data frames, a frame that was sent again among them each time.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize)]
pub struct Levels {
    pub frames: u64,
    /// The level of the frames in their middle, and of the weakest and the strongest, in dBm at the listener.
    pub median_dbm: Option<i8>,
    pub weakest_dbm: Option<i8>,
    pub strongest_dbm: Option<i8>,
    /// How many went by each rate, by its name; those whose rate the listener does not tell are left out.
    pub rates: BTreeMap<String, u64>,
    /// How many of them came in an HE MU PPDU.
    pub in_he_mu: u64,
}

/// The data frames to `receiver` in the capture `octets`.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn levels(octets: &[u8], receiver: Eui48) -> Result<Levels, Refusal> {
    let mut heard = Levels::default();
    let mut signals: Vec<Dbm> = Vec::new();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let Ok(addresses) = AddressFields::parse(received.frame) else {
            continue;
        };
        if addresses.control().kind() != FrameType::Data || addresses.receiver() != receiver {
            continue;
        }
        heard.frames = heard.frames.saturating_add(1);
        signals.extend(received.signal);
        if received.he == Some(HePpdu::Mu) {
            heard.in_he_mu = heard.in_he_mu.saturating_add(1);
        }
        if let Some(rate) = received.rate {
            let count = heard.rates.entry(name(rate)).or_default();
            *count = count.saturating_add(1);
        }
    }
    signals.sort_unstable();
    heard.weakest_dbm = signals.first().map(|one| one.get());
    heard.strongest_dbm = signals.last().map(|one| one.get());
    heard.median_dbm = signals.get(signals.len() / 2).map(|one| one.get());
    Ok(heard)
}

/// Frames of one kind by one rate from one sender.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
pub struct Sent {
    pub frames: u64,
    /// The mean of their levels at the listener, each of which is told in whole dBm.
    pub mean_dbm: f64,
}

/// The frames that `sender` names itself in, by their kind and their rate, as `BlockAck Ofdm24M`; those that came damaged,
/// and those of which the listener told no rate or no level, are left out. An Ack and a CTS name no sender.
///
/// # Errors
/// It is no pcap file of radiotap, or it is cut.
pub fn sent_by(octets: &[u8], sender: Eui48) -> Result<BTreeMap<String, Sent>, Refusal> {
    let mut sums: BTreeMap<String, (u64, i64)> = BTreeMap::new();
    for record in Records::new(octets)? {
        let record = record?;
        let Some(received) = radiotap::read(record.octets).filter(|one| one.fcs != Fcs::Failed)
        else {
            continue;
        };
        let Ok(addresses) = AddressFields::parse(received.frame) else {
            continue;
        };
        let (Some(rate), Some(signal)) = (received.rate, received.signal) else {
            continue;
        };
        if addresses.transmitter() != Some(sender) {
            continue;
        }
        let control = addresses.control();
        let kind = match control.kind() {
            FrameType::Control => format!("{:?}", control.control_subtype()),
            kind => format!("{kind:?}"),
        };
        let (frames, sum) = sums.entry(format!("{kind} {}", name(rate))).or_default();
        *frames = frames.saturating_add(1);
        *sum = sum.saturating_add(signal.get().into());
    }
    let sent = sums.into_iter().map(|(name, (frames, sum))| {
        let mean_dbm = sum as f64 / frames as f64;
        (name, Sent { frames, mean_dbm })
    });
    Ok(sent.collect())
}

fn name(rate: PhyRate) -> String {
    match rate {
        PhyRate::Legacy(rate) => format!("{rate:?}"),
        PhyRate::Ht(rate) => format!(
            "HT MCS {}{}",
            rate.mcs().index(),
            if rate.short_gi() { " short" } else { "" }
        ),
        PhyRate::He(rate) => format!("HE MCS {} {:?}", rate.mcs().index(), rate.gi_ltf()),
    }
}
