//! Finite discovery workload and its evidence contract; no hardware operations.
use std::time::Duration;

use oer_protocols_ieee80211_wire::channel::{ChannelWidth, Ghz2_4Channel};
use serde::{Deserialize, Serialize};

pub const READY: &str = "probe-source-v1 ready";

pub const REQUESTS: u16 = 401;
/// The time between two requests of one source's run.
const PACE: Duration = Duration::from_millis(5);
pub const MAX_LATENESS: Duration = Duration::from_millis(4);

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub ssid: String,
    pub channel: u8,
}

impl Config {
    /// The channel the load goes on.
    ///
    /// # Errors
    /// The SSID or the channel is none the load takes.
    pub fn validate(&self) -> Result<Ghz2_4Channel, &'static str> {
        if self.ssid.is_empty() || self.ssid.len() > 32 || self.ssid.chars().any(char::is_control) {
            return Err("probe load requires a 1..32-byte SSID without controls");
        }
        // Channel 14 is no channel of the lab's country.
        Ghz2_4Channel::new(self.channel, ChannelWidth::Mhz20)
            .ok()
            .filter(|channel| channel.primary() <= 13)
            .ok_or("probe load requires a 2.4-GHz channel 1..13")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    /// From the workload's start.
    pub offset: Duration,
    pub sequence: u16,
    pub source: [u8; 6],
}

pub fn request(index: u16) -> Option<Request> {
    let after = |seconds, paces: u16| {
        Duration::from_secs(seconds).saturating_add(PACE.saturating_mul(paces.into()))
    };
    let (offset, suffix) = match index {
        0 => (after(1, 0), 0),
        1..=200 => (after(3, index - 1), 0),
        201..=400 => (after(6, index - 201), index - 200),
        _ => return None,
    };
    let [hi, lo] = suffix.to_be_bytes();
    Some(Request {
        offset,
        sequence: index,
        source: [2, 0x4f, 0x45, 0x52, hi, lo],
    })
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Report {
    pub bssid: [u8; 6],
    pub submitted: u16,
    pub maximum_lateness_us: u64,
    pub error: Option<String>,
}

impl Report {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.bssid == [0; 6]
            || self.bssid[0] & 1 != 0
            || self.error.is_some()
            || self.submitted != REQUESTS
            || Duration::from_micros(self.maximum_lateness_us) > MAX_LATENESS
        {
            return Err("probe injection did not complete the timed workload");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
