//! The operations a client asks of the lab router, through the LAB
//! service's protocol (`oer_lab_client::protocol`, which carries
//! them as its payload), and the vocabulary they name: the station
//! profile's channel width and the access categories of the AP radio's
//! airtime limits.

use std::{net::Ipv4Addr, time::Duration};

use serde::{Deserialize, Serialize};

/// The width of the station profile's channel.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouterChannelWidth {
    /// HT 20 MHz.
    #[default]
    Ht20,
    /// HT 40 MHz, the secondary channel below the primary on channels 5 to
    /// 13 and above it on 1 to 4.
    Ht40,
    /// HE 20 MHz, 802.11ax on: the HE20 station profile. Every other width
    /// runs with HE off.
    He20,
}

/// An access category of the AP radio's airtime queue limits.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouterAccessCategory {
    Vo,
    Vi,
    Be,
    Bk,
}

/// How many echo requests a series has: a number in the record, one of two
/// one step inside.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "u16", into = "u16")]
pub enum EchoCount {
    Ten,
    Hundred,
}

impl EchoCount {
    /// The requests of the series.
    pub const fn get(self) -> u16 {
        match self {
            Self::Ten => 10,
            Self::Hundred => 100,
        }
    }
}

impl From<EchoCount> for u16 {
    fn from(count: EchoCount) -> Self {
        count.get()
    }
}

impl TryFrom<u16> for EchoCount {
    type Error = &'static str;

    fn try_from(count: u16) -> Result<Self, Self::Error> {
        match count {
            10 => Ok(Self::Ten),
            100 => Ok(Self::Hundred),
            _ => Err("a series of echoes has 10 requests or 100"),
        }
    }
}

/// The width a capture listens at, and the side of the primary its secondary channel lies on.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CaptureWidth {
    Ht20,
    Ht40Above,
    Ht40Below,
}

/// The octets of each frame that a capture keeps where nobody asks for more: radiotap, whose
/// header was 86 octets at most, the longest MAC header with CCMP's, and the start of the body.
pub const CAPTURE_OCTETS: u16 = 128;

const fn capture_octets() -> u16 {
    CAPTURE_OCTETS
}

/// What `tcpdump` counted of a capture.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureCounts {
    /// The frames it wrote.
    pub captured: u64,
    /// The frames that its filter took, those among them that it was stopped before writing.
    pub received: u64,
    /// The frames that the kernel dropped, its buffer being full.
    pub dropped: u64,
}

/// When a capture surely listened, by the clock of the router, which stamps its frames: each
/// time since the epoch.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureListened {
    /// Read after `tcpdump` said that it listens and before the client heard `Ready`.
    pub from: Duration,
    /// Read after the stop was asked: what came before it is whole.
    pub until: Duration,
}

/// A capture that ended as asked and left nothing behind.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureReport {
    pub interface: String,
    /// The primary channel, the width and the centre, as the radio said them back.
    pub channel: u8,
    pub width: CaptureWidth,
    pub centre_mhz: u16,
    /// The octets kept of each frame.
    pub octets: u16,
    pub listened: CaptureListened,
    /// How long it went on after `listened.until`.
    pub went_on_ms: u64,
    pub bytes: u64,
    pub counts: CaptureCounts,
    pub exit: String,
    pub diagnostics: String,
}

/// One operation on the lab router.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "router", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RouterOperation {
    /// Apply the WPA2 station profile with `ssid` and `passphrase` on
    /// `channel`, one the stand file's `[router]` allows, `width` wide, to
    /// the stand's AP; its isolated network forwards UDP and TCP between its
    /// stations and `forward_host` when given (a run's load generator or TCP
    /// peer on the host), and its DHCP server serves. Result: the applied
    /// profile's description.
    ApplyStationProfile {
        ssid: String,
        passphrase: String,
        channel: u8,
        /// Absent from a client older than the width: HT20.
        #[serde(default)]
        width: RouterChannelWidth,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        forward_host: Option<Ipv4Addr>,
    },
    /// Check that the router has its observation tools.
    VerifyObservationTools,
    /// Check that the AP's runtime state matches a WPA2 profile.
    VerifyRuntime,
    /// The AP's group rekey interval, in seconds; null where it renews none.
    GroupRekeySeconds,
    /// What the AP knows of station `mac`.
    Station { mac: String },
    /// What the AP's driver reports of station `mac`'s link: its counters,
    /// the rates of its last frames each way, the AP's channel width, the
    /// survey of the channel in use, and the station's per-TID and the
    /// radio's transmit queues. Result: a [`crate::station_link::StationLink`].
    StationLink { mac: String },
    /// Station `mac`'s DHCP lease, if it has one. Result: its `address` and
    /// what is left of it, `remaining`: `{"seconds":N}`, or `"no-end"`.
    Lease { mac: String },
    /// `count` pings from the router to `address`, a second apart.
    Ping { address: Ipv4Addr, count: EchoCount },
    /// Ask the AP to deauthenticate station `mac`.
    Deauthenticate { mac: String },
    /// Have the isolated station network's DHCP server serve (`serve`) or
    /// stop answering; refused before a station profile applied the
    /// network. A later station profile serves again. Result:
    /// `{ "serving": bool }`, as read back from the router.
    StationDhcp { serve: bool },
    /// Prepare the routed network's check. Result: the state before.
    PrepareNetwork,
    /// Check the routed network against its state `before`.
    VerifyNetwork { before: String },
    /// Watch `count` echo requests to `address` and their replies until
    /// the operation stops or the observer ends. Result: the echoes.
    CaptureEchoes { address: Ipv4Addr, count: EchoCount },
    /// Watch the AP's log for station `mac`'s departure until the
    /// operation stops. Result: what it saw.
    Departure { mac: String },
    /// Set access category `ac`'s airtime queue limits (mac80211's AQL) on
    /// the AP radio to `low_us`/`high_us` of estimated airtime, and station
    /// `station`'s own limits too when given: mac80211 keeps a station's
    /// limits that differ from the radio's old ones. A station associating
    /// later starts with the radio's. Needs the router held exclusively.
    /// The service journals the intent before anything is written, then the
    /// confirmed or unconfirmed result; an intent it cannot journal writes
    /// nothing. The router's end state after the lease has every category
    /// at mac80211's defaults again; a station's own limits end with the
    /// station. Result: the router's `station::airtime::Airtime`, read back
    /// after the write.
    SetAirtimeLimit {
        ac: RouterAccessCategory,
        low_us: u32,
        high_us: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        station: Option<String>,
    },
    /// The AP radio's airtime limits and total threshold, and station
    /// `mac`'s own limits and pending airtime when given. Result: the
    /// router's `station::airtime::Airtime`.
    AirtimeLimits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mac: Option<String>,
    },
    /// Capture `channel`, `width` wide, which lies in a range of the air that a
    /// lease claims (the run's that the router stands beside), the first `octets` of each frame, on a monitor interface the operation creates on the idle AP radio, until
    /// the operation stops, IPv6 off on it and only received packets
    /// captured (`tcpdump -Q in`: what the host's own stack sends through
    /// it is left out; copies mac80211 delivers of transmitted frames may
    /// stay). The output is the pcap stream alone (radiotap
    /// headers, link type 127); an output the client does not take ends
    /// the capture. Once `tcpdump` listens the client hears `Ready`, apart
    /// from the bytes; a capture that never listens ends without it. Every
    /// ending stops `tcpdump`, waits for its exit and removes the
    /// interface. A stop is taken up a second and a half later, so that
    /// each frame from before it is in the stream. A width that the radio
    /// did not take refuses the start. Needs the router held exclusively.
    /// Result: a [`CaptureReport`].
    MonitorCapture {
        channel: u8,
        width: CaptureWidth,
        #[serde(default = "capture_octets")]
        octets: u16,
    },
}

#[cfg(test)]
mod tests;
