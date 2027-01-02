//! The operations a client asks of the Wi-Fi radio of the laboratory's laptop, through the LAB
//! service's protocol.

use serde::{Deserialize, Serialize};

use crate::router::{CaptureWidth, EchoCount, RouterChannelWidth, RouterSecurity};
use crate::station::StationProfile;

/// One operation on the laptop's radio.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "laptop", rename_all = "kebab-case", deny_unknown_fields)]
pub enum LaptopOperation {
    /// Listen as the router's [`MonitorCapture`] does, by the same words: on `channel`, `width` wide, which lies in a
    /// range of the air that a lease claims, the first `octets` of each frame. The output is the pcap stream alone,
    /// and the client hears `Ready` once it listens. Result: a [`CaptureReport`].
    ///
    /// It shows that a frame was sent, and never that none was: beside the router's radio, which heard all of
    /// 480 frames of 40 MHz twice, it missed 11 and 72.
    ///
    /// SOURCE: the stand, 2026-12-28, runs `radio-pair-1798425746574538306` and `radio-pair-1798450593601843147`.
    ///
    /// [`MonitorCapture`]: crate::router::RouterOperation::MonitorCapture
    /// [`CaptureReport`]: crate::router::CaptureReport
    Listen {
        channel: u8,
        width: CaptureWidth,
        octets: u16,
    },
    /// Be the access point of the network `ssid` on `channel` until the operation stops. The client hears `Ready` once
    /// it is on the air. A network of [`LaptopNetwork::Ht`] has a DHCP server and answers a ping at
    /// [`SERVED_ADDRESS`]. The lease holds the air. Result: a [`LaptopServed`].
    Serve {
        ssid: String,
        passphrase: String,
        channel: u8,
        network: LaptopNetwork,
    },
    /// Join the access point of `profile`, and leave it when the operation stops. The output is a [`StationJoined`],
    /// and then the client hears `Ready`. What leaves from another address of the laptop's goes its own way as
    /// before. The lease holds the air. Result: a [`StationLeft`].
    ///
    /// [`StationJoined`]: crate::station::StationJoined
    /// [`StationLeft`]: crate::station::StationLeft
    Join { profile: StationProfile },
    /// Try for `seconds`, 1 to 60, to join the access point of `profile`, which may refuse it, and leave. Its address is
    /// not asked for. The lease holds the air. Result: a [`StationTried`](crate::station::StationTried).
    Try {
        profile: StationProfile,
        seconds: u8,
    },
    /// `count` pings, a second apart, to `address` from the laptop's address in the network that a [`Self::Join`] or a
    /// [`Self::Serve`] beside this operation is in. The lease holds the air. Result: the report of `ping`, the
    /// router's.
    Ping {
        address: core::net::Ipv4Addr,
        count: EchoCount,
    },
}

impl core::fmt::Debug for LaptopOperation {
    /// Without the passphrase.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Listen { channel, width, .. } => write!(f, "Listen({channel}, {width:?})"),
            Self::Serve {
                ssid,
                channel,
                network,
                ..
            } => write!(f, "Serve({ssid}, {channel}, {network:?})"),
            Self::Join { profile } => write!(f, "Join({profile:?})"),
            Self::Try { profile, seconds } => write!(f, "Try({profile:?}, {seconds})"),
            Self::Ping { address, count } => write!(f, "Ping({address}, {count:?})"),
        }
    }
}

/// The laptop's own address in a network that it serves.
pub const SERVED_ADDRESS: core::net::Ipv4Addr = core::net::Ipv4Addr::new(10, 232, 0, 1);

/// What the laptop's network is.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaptopNetwork {
    /// 802.11b, 20 MHz: a neighbour for others, joined by WPA2 and carrying nothing.
    Dsss,
    Ht {
        width: RouterChannelWidth,
        security: RouterSecurity,
        coexistence: LaptopCoexistence,
        beacons: LaptopBeacons,
        name: LaptopName,
    },
}

/// Whether the laptop's network says its name in Message 3 of the 4-way handshake to a station that asks for it (IEEE
/// Std 802.11-2024, 12.7.6.4).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaptopName {
    Unsaid,
    Protected,
}

/// Whether the laptop's network protects its beacons.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaptopBeacons {
    Open,
    /// By a key that each station gets that protects its management frames (IEEE Std 802.11-2024, 11.52), and that is
    /// renewed with the group's every [`PROTECTED_REKEY_SECONDS`]. The network's address is [`PROTECTED_BSSID`]: a MIC
    /// covers it, so a beacon that is kept shows nobody's.
    ///
    /// SOURCE: the stand, 2026-12-29: the router's radio sends its beacons open whatever its settings say
    /// (`station-1798501470694433094`).
    Protected,
}

/// The address of a network of [`LaptopBeacons::Protected`], a local one of nobody's device.
pub const PROTECTED_BSSID: &str = "02:00:00:00:00:0d";
/// How often it renews its group's keys.
pub const PROTECTED_REKEY_SECONDS: u16 = 30;

/// What the laptop's network does about others on the channels that a 40 MHz one covers.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaptopCoexistence {
    /// It stays as wide as it was told to be, whatever its stations report.
    Ignored,
    /// It looks for others before it is 40 MHz wide, asks its stations for them each `scan_seconds`, 10 to 900, and
    /// narrows by their reports.
    Heeded { scan_seconds: u16 },
    /// The same, but that it does not look itself: it begins at 40 MHz beside whatever is there, and a station's report
    /// has something to narrow. For that one run, by a patch of ours (`lab/linux-net/hostapd`).
    HeededUnscanned { scan_seconds: u16 },
}

/// A network that the laptop served.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LaptopServed {
    /// How wide it came up.
    pub began: RouterChannelWidth,
    /// How wide it was as it was stopped.
    pub ended: RouterChannelWidth,
    /// How often a station joined it.
    pub joins: u32,
}
