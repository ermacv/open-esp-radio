//! A series of echoes on a machine of the laboratory's, and its report.

use core::net::Ipv4Addr;
use std::time::Duration;

use oer_lab_records::{router::EchoCount, spans};
use serde::{Deserialize, Serialize};

/// The time between two echo requests of a series.
pub const ECHO_INTERVAL: Duration = Duration::from_secs(1);
/// What a series may take beyond its requests, an interval each.
pub const ECHO_SPARE: Duration = Duration::from_secs(15);

/// How long a series of `count` echo requests lasts, and `spare`.
pub fn series(count: EchoCount, spare: Duration) -> Duration {
    ECHO_INTERVAL
        .saturating_mul(count.get().into())
        .saturating_add(spare)
}

/// A series of `count` to `address`, from the address `from` where the machine has several ways there. It ends with
/// 1 where an echo was lost, and its report says which.
pub fn script(address: Ipv4Addr, count: EchoCount, from: Option<Ipv4Addr>) -> String {
    let from = from.map_or_else(String::new, |from| format!(" -I {from}"));
    format!(
        "LC_ALL=C ping -n -c {} -i {} -W 1{from} {address}",
        count.get(),
        ECHO_INTERVAL.as_secs()
    )
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ping {
    pub sent: u32,
    pub received: u32,
    #[serde(rename = "interval_ms", with = "spans::millis")]
    pub interval: Duration,
    /// Arrival order, including duplicates. Lost sequences have no entry.
    pub replies: Vec<PingReply>,
    pub rtt: Option<PingRtt>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PingReply {
    pub sequence: u16,
    #[serde(rename = "rtt_us", with = "spans::micros")]
    pub rtt: Duration,
    pub duplicate: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PingRtt {
    #[serde(rename = "min_us", with = "spans::micros")]
    pub min: Duration,
    #[serde(rename = "avg_us", with = "spans::micros")]
    pub avg: Duration,
    #[serde(rename = "max_us", with = "spans::micros")]
    pub max: Duration,
    /// BusyBox reports min/avg/max without a deviation.
    #[serde(rename = "mdev_us", with = "spans::micros::absent")]
    pub mdev: Option<Duration>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PingParseError {
    MissingPacketSummary,
    RepeatedPacketSummary,
    InvalidPacketSummary,
    ContradictoryCounts,
    InvalidReply,
    InvalidRoundTripTime,
    RepeatedRoundTripSummary,
    InvalidRoundTripSummary,
}
impl std::fmt::Display for PingParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MissingPacketSummary => "missing ping packet summary",
            Self::RepeatedPacketSummary => "repeated ping packet summary",
            Self::InvalidPacketSummary => "invalid ping packet summary",
            Self::ContradictoryCounts => "contradictory ping counts",
            Self::InvalidReply => "invalid ping reply",
            Self::InvalidRoundTripTime => "invalid ping round-trip time",
            Self::RepeatedRoundTripSummary => "repeated ping round-trip summary",
            Self::InvalidRoundTripSummary => "invalid ping round-trip summary",
        })
    }
}
impl std::error::Error for PingParseError {}

/// Parse native iputils or BusyBox output without retaining headers or addresses.
/// A missing RTT summary stays absent; it is never reconstructed from replies.
pub fn parse(text: &str) -> std::result::Result<Ping, PingParseError> {
    use PingParseError as Error;
    let mut counts = None;
    let mut replies = Vec::new();
    let mut rtt = None;
    for line in text.lines().map(str::trim) {
        if line.contains("packets transmitted") {
            if counts.is_some() {
                return Err(Error::RepeatedPacketSummary);
            }
            let mut fields = line.split(',');
            let sent = fields.next().ok_or(Error::InvalidPacketSummary)?;
            let received = fields.next().ok_or(Error::InvalidPacketSummary)?;
            let sent = sent.split_whitespace().collect::<Vec<_>>();
            let [sent, "packets", "transmitted"] = sent.as_slice() else {
                return Err(Error::InvalidPacketSummary);
            };
            let sent = sent
                .parse::<u32>()
                .map_err(|_| Error::InvalidPacketSummary)?;
            let received = received.split_whitespace().collect::<Vec<_>>();
            let received = match received.as_slice() {
                [received, "received"] | [received, "packets", "received"] => received
                    .parse::<u32>()
                    .map_err(|_| Error::InvalidPacketSummary)?,
                _ => return Err(Error::InvalidPacketSummary),
            };
            counts = Some((sent, received));
        } else if line.contains(" bytes from ") {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            let sequence = fields
                .iter()
                .find_map(|field| {
                    field
                        .strip_prefix("icmp_seq=")
                        .or_else(|| field.strip_prefix("seq="))
                })
                .ok_or(Error::InvalidReply)?
                .parse()
                .map_err(|_| Error::InvalidReply)?;
            let mut fields = fields.iter();
            let time = fields
                .find_map(|field| field.strip_prefix("time="))
                .ok_or(Error::InvalidReply)?;
            if fields.next().copied() != Some("ms") {
                return Err(Error::InvalidReply);
            }
            replies.push(PingReply {
                sequence,
                rtt: ping_time(time)?,
                duplicate: line.contains("DUP!"),
            });
        } else if line.starts_with("rtt ") || line.starts_with("round-trip ") {
            if rtt.is_some() {
                return Err(Error::RepeatedRoundTripSummary);
            }
            let (names, values) = line
                .split_once(" = ")
                .ok_or(Error::InvalidRoundTripSummary)?;
            let values = values
                .strip_suffix(" ms")
                .ok_or(Error::InvalidRoundTripSummary)?;
            let values = values.split('/').collect::<Vec<_>>();
            let (min, avg, max, mdev) = match (names, values.as_slice()) {
                ("rtt min/avg/max/mdev", [min, avg, max, mdev]) => {
                    (*min, *avg, *max, Some(ping_time(mdev)?))
                }
                ("round-trip min/avg/max", [min, avg, max]) => (*min, *avg, *max, None),
                _ => return Err(Error::InvalidRoundTripSummary),
            };
            rtt = Some(PingRtt {
                min: ping_time(min)?,
                avg: ping_time(avg)?,
                max: ping_time(max)?,
                mdev,
            });
        } else {
            // Its heading, and the hosts that answered for the address.
        }
    }
    let (sent, received) = counts.ok_or(Error::MissingPacketSummary)?;
    if sent > u32::from(EchoCount::Hundred.get()) || received > sent {
        return Err(Error::ContradictoryCounts);
    }
    Ok(Ping {
        sent,
        received,
        interval: ECHO_INTERVAL,
        replies,
        rtt,
    })
}

/// Decimal milliseconds, exact to the microsecond, without float rounding.
fn ping_time(text: &str) -> std::result::Result<Duration, PingParseError> {
    let invalid = PingParseError::InvalidRoundTripTime;
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || !whole.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(invalid);
    }
    let fraction = fraction.trim_end_matches('0');
    let scale = match fraction.len() {
        0 => 0,
        1 => 100,
        2 => 10,
        3 => 1,
        _ => return Err(invalid),
    };
    let fractional_us = if fraction.is_empty() {
        0
    } else {
        fraction
            .parse::<u64>()
            .ok()
            .and_then(|value| value.checked_mul(scale))
            .ok_or(invalid)?
    };
    whole
        .parse::<u64>()
        .ok()
        .and_then(|value| value.checked_mul(1000))
        .and_then(|value| value.checked_add(fractional_us))
        .map(Duration::from_micros)
        .ok_or(invalid)
}

#[cfg(test)]
mod tests;
