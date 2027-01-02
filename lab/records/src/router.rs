//! The operations a client asks of the lab router, through the LAB
//! service's protocol (`oer_lab_client::protocol`, which carries
//! them as its payload), and the vocabulary they name: what the
//! station profile's network is and the access categories of the AP radio's
//! airtime limits.

use std::{net::Ipv4Addr, time::Duration};

use serde::{Deserialize, Serialize};

/// The name that the station network's server knows ([`RouterOperation::StationNames`]), which is the router's own there, and
/// for how long it holds. `test` is nobody's (RFC 6761, 6.2).
pub const STATION_NAME: &str = "oer-router.test";
pub const STATION_NAME_HOLDS_SECONDS: u32 = 90;
/// The router's address on the station network.
pub const STATION_GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 231, 0, 1);

/// How wide a channel of 2.4 GHz is, and on which side of its primary its secondary lies.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouterChannelWidth {
    Mhz20,
    Mhz40Above,
    Mhz40Below,
}

/// What the network's frames may be at the most, and how wide: a network without HT has
/// 20 MHz alone, so it names none.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouterFormat {
    /// 802.11b and 802.11g rates.
    NonHt,
    Ht(RouterChannelWidth),
    /// 802.11ax. The router's OpenWrt chooses the side of an HE network's secondary by itself:
    /// above on channels 1 to 6, below on 7 to 13.
    He {
        width: RouterChannelWidth,
        basic: HeBasicSet,
    },
}

/// The HE-MCSs that an HE network demands of each station, of one spatial stream where no more is said.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeBasicSet {
    /// 0 to 7, which every HE station has.
    To7,
    To9,
    To11,
    /// 0 to 7 of each of eight streams: the field of all zeroes, which the router has not itself.
    EightStreams,
}

/// The guard interval of an HE PPDU.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeGuard {
    Ns800,
    Ns1600,
    Ns3200,
}

/// One rate of one spatial stream, by which the router sends the stations of its format.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum HeldRate {
    /// MCS 0 to 7. The guard interval stays the router's choice.
    Ht { mcs: u8 },
    /// HE-MCS 0 to 11.
    He { mcs: u8, guard: HeGuard },
}

/// HE PPDUs of one way, by who shares them.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SharedWay {
    /// Those of one user among them.
    pub all: u64,
    /// Of several users by spatial streams, MU-MIMO.
    pub by_streams: u64,
    /// Of several users by resource units, OFDMA.
    pub by_units: u64,
}

/// What the access point's radio counted of HE PPDUs while it was asked to.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SharedPpdus {
    /// What it sent.
    pub sent: SharedWay,
    /// What stations sent it because a Trigger of its asked them to.
    pub triggered: SharedWay,
}

/// What the router knows of a station: its radio's word of the association, and its program's of the formats.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouterStation {
    pub present: bool,
    pub authenticated: bool,
    pub associated: bool,
    pub authorized: bool,
    /// The program holds it for a station of HT, and of HE.
    pub ht: bool,
    pub he: bool,
}

impl RouterStation {
    pub const fn joined(self) -> bool {
        self.present && self.authenticated && self.associated && self.authorized
    }
}

/// The protection of management frames that a WPA2 network has.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ManagementProtection {
    Off,
    /// A station with it and one without it both join.
    Offered,
    Required,
}

/// Whether a network of WPA2 and WPA3 also has the elements of RSN overriding, by which a
/// station that knows them joins otherwise than one that does not.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RsnOverriding {
    Without,
    /// Beside the RSN element, which offers SAE too.
    With,
    /// SAE is in the elements of overriding alone, and the RSN element offers the pre-shared key alone: a station
    /// that does not know them joins by WPA2.
    Alone,
}

/// What a network of WPA2 and WPA3 says to a station that joined by SAE: whether it may come by the pre-shared key
/// another time.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PersonalTransition {
    /// Nothing: it goes on.
    Open,
    /// It is over (WPA3 Specification 4.0, 9: the Transition Disable KDE's bit 0).
    Over,
}

/// How a station joins the network, always with a passphrase and CCMP. WPA3 requires the
/// protection of management frames, and beside WPA2 offers it: neither has a choice to name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouterSecurity {
    Wpa2(ManagementProtection),
    Wpa3,
    Wpa2AndWpa3 {
        overriding: RsnOverriding,
        transition: PersonalTransition,
    },
}

/// What the network does about others on the channels that a 40 MHz one covers.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RouterCoexistence {
    /// Nothing: it stays as wide as it was told to be. For figures of throughput.
    Ignored,
    /// It asks its stations to look for others each `scan_seconds`, 10 to 900, and narrows where one
    /// reports some.
    Heeded { scan_seconds: u16 },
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

/// A second network of the radio, of which the profile's beacons tell: the two are a set of BSSIDs with one beacon (IEEE Std
/// 802.11-2024, 11.1.3.8).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RouterToldNetwork {
    pub ssid: String,
    pub passphrase: String,
    pub security: RouterSecurity,
}

/// One operation on the lab router.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "router", rename_all = "kebab-case", deny_unknown_fields)]
pub enum RouterOperation {
    /// Bring the stand's AP to a network of `ssid` and `passphrase` on `channel`, one that the stand
    /// file's `[router]` allows, of `format`, which its `phys` and the radio itself offer, joined by
    /// `security`; its isolated network forwards UDP and TCP between its
    /// stations and `forward_host` when given (a run's load generator or TCP
    /// peer on the host), and its DHCP server serves. What the router then runs
    /// is held against this before the operation ends. Result: the applied
    /// profile's description.
    ApplyStationProfile {
        ssid: String,
        passphrase: String,
        /// The identifier of the password in SAE: 1 to 32 letters, digits, `.`, `_` and `-`, of a network that has
        /// SAE. A station finds the password by it alone, with hash to element alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        password_identifier: Option<String>,
        channel: u8,
        format: RouterFormat,
        security: RouterSecurity,
        coexistence: RouterCoexistence,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        forward_host: Option<Ipv4Addr>,
        /// Of an HE network alone. Its stations are on the same isolated network.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        told: Option<RouterToldNetwork>,
    },
    /// The told network of the applied profile ends, and the profile's goes on. Result: null, once its interface is gone.
    EndToldNetwork,
    /// Join the access point of `profile`, on one of the router's channels, and leave it when the operation stops. The
    /// output is a [`StationJoined`], and then the client hears `Ready`. With `forward_host` what that host sends to
    /// [`ACCESS_POINT_OVER_THE_ROUTER`] reaches the access point by the router's radio, and the answers come back.
    /// Result: a [`StationLeft`].
    ///
    /// [`StationJoined`]: crate::station::StationJoined
    /// [`StationLeft`]: crate::station::StationLeft
    /// [`ACCESS_POINT_OVER_THE_ROUTER`]: crate::station::ACCESS_POINT_OVER_THE_ROUTER
    Join {
        profile: crate::station::StationProfile,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        forward_host: Option<Ipv4Addr>,
    },
    /// The same by so many `clients` of the radio at once, 1 to 15, each with an address of its own on the air
    /// ([`address_of_many`](crate::station::address_of_many)) and one from the access point's DHCP server. The output is a list of their [`StationJoined`]s. What `forward_host` sends to the address that is so many
    /// behind [`ACCESS_POINT_OVER_THE_ROUTER`] as the client is in that list goes by that client. Result: a list of their
    /// [`StationLeft`]s.
    ///
    /// [`StationJoined`]: crate::station::StationJoined
    /// [`StationLeft`]: crate::station::StationLeft
    /// [`ACCESS_POINT_OVER_THE_ROUTER`]: crate::station::ACCESS_POINT_OVER_THE_ROUTER
    JoinMany {
        profile: crate::station::StationProfile,
        clients: u8,
        /// Their aggregates go by this rate alone, in place of the firmware's choice, and a lone frame by the fastest basic rate of the
        /// network.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        held: Option<HeldRate>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        forward_host: Option<Ipv4Addr>,
    },
    /// Of those of a [`Self::JoinMany`] that runs, `client` leaves, counted from zero, and tells the access point. Result: null.
    LeaveOne { client: u8 },
    /// Take the applied network off the air, as a router that is switched off by its owner: its
    /// stations are told. Its settings stay. Result: null, once the radio has no interface.
    StopAccessPoint,
    /// Take it off the air as a router that lost its power: its stations are told nothing. Its settings stay. Result:
    /// null, once its interface is down.
    VanishAccessPoint,
    /// Have the applied network back on the air as it was. Result: null, once its interface is an
    /// access point on its channel.
    StartAccessPoint,
    /// Check that the router has its observation tools.
    VerifyObservationTools,
    /// The AP's group rekey interval, in seconds; null where it renews none.
    GroupRekeySeconds,
    /// What the AP knows of station `mac`. Result: a [`RouterStation`].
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
    /// Have the router forget the hardware address of the station at `address`, so that it asks everybody for it before it
    /// sends the next packet there. Result: what it knew of it before and right behind.
    ForgetStation { address: Ipv4Addr },
    /// Ask the AP to deauthenticate station `mac`.
    Deauthenticate { mac: String },
    /// Have the isolated station network's DHCP server serve (`serve`) or
    /// stop answering; refused before a station profile applied the
    /// network. A later station profile serves again. Result:
    /// `{ "serving": bool }`, as read back from the router.
    StationDhcp { serve: bool },
    /// Have the isolated station network's server answer questions of names (`serve`), or not, as the network is made.
    /// It knows [`STATION_NAME`] alone: of every other name in `test` it says that there is none, and a name of anywhere
    /// else it refuses. A lease names it as the server from then on. Refused before a station profile applied the
    /// network, and a later one takes it away. Result: `{ "serving": bool }`, as read back from the router.
    StationNames { serve: bool },
    /// Have the router drop, without a word, all that it would carry to the station at `address` or from it, for
    /// `seconds` from now: for the others it has gone. The router itself still answers it. The router ends it by its own
    /// time, whoever asked for it. Refused for an address outside the station network and for more than two minutes.
    StationUnreached { address: Ipv4Addr, seconds: u16 },
    /// Take away what [`Self::StationUnreached`] left, its time over or not, and read back that nothing is left.
    StationReached,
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
    /// Have the AP send the stations of `rate`'s format by that rate alone, in place of its firmware's choice, until the
    /// operation stops, which allows every rate again. Once it is so the client hears `Ready`. Needs the router held
    /// exclusively. Result: null.
    HoldRate { rate: HeldRate },
    /// Have the AP's radio send nothing above `dbm`, 1 to 20, its beacons among it, until the operation stops, which gives
    /// its own power back. Once the radio says that it is so the client hears `Ready`. Needs the router held exclusively.
    /// Result: null, where the radio has the power that it had before; else the operation fails.
    LimitPower { dbm: u8 },
    /// Have the AP's radio count its HE PPDUs by who shares them, until the operation stops, which ends the count. Once it
    /// counts the client hears `Ready`. Needs the router held exclusively. Result: a [`SharedPpdus`] of that time.
    CountSharedPpdus,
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
