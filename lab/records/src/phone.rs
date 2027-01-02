//! The operations a client asks of the lab's phone, through the LAB
//! service's protocol (`oer_lab_client::protocol`, which carries them as its
//! payload), and their results. The phone is a person's: no record has a place
//! for the name of a network that is not ours, or for the phone's own address.

use std::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::router::EchoCount;

/// One operation on the phone. A name is up to 32 letters, digits, `-` and
/// `_`; a passphrase is 8 to 63 letters and digits.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "phone", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PhoneOperation {
    /// Where its Wi-Fi is. Result: a [`PhoneWifi`].
    State,
    /// The country whose rules its Wi-Fi goes by: what it takes from the networks around it, and by which it leaves channels out.
    /// Result: a [`PhoneCountry`].
    Country,
    /// Whether its radio hears the network `ssid`, by a scan of its own, whatever its screen shows: no other network leaves the
    /// phone. Result: a [`PhoneHears`].
    Hears { ssid: String },
    /// Switch its Wi-Fi off and on again, and wait until it is on. Result: null.
    RestartWifi,
    /// Offer the phone the network `ssid`, which it joins by itself, and wait for an address. The offer stands, and the phone
    /// comes back to the network by itself, until it is taken back, by [`Self::Forget`] or by the lease's end. Result: a
    /// [`PhoneJoined`].
    Join { ssid: String, by: PhoneKey },
    /// `count` pings from the phone to `address`, a second apart. Result: a
    /// [`PhoneEchoes`].
    Ping { address: Ipv4Addr, count: EchoCount },
    /// Have the phone's system look up `name` of the local network, `name.local`, by one ping. Result: a [`PhoneFound`].
    Find { name: String },
    /// Forget the network `ssid`, which the phone was offered. Result:
    /// null.
    Forget { ssid: String },
}

impl core::fmt::Debug for PhoneOperation {
    /// Without the passphrase.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::State => f.write_str("State"),
            Self::Country => f.write_str("Country"),
            Self::Hears { ssid } => write!(f, "Hears({ssid})"),
            Self::RestartWifi => f.write_str("RestartWifi"),
            Self::Join { ssid, by } => write!(f, "Join({ssid}, {by:?})"),
            Self::Ping { address, count } => write!(f, "Ping({address}, {})", count.get()),
            Self::Find { name } => write!(f, "Find({name})"),
            Self::Forget { ssid } => write!(f, "Forget({ssid})"),
        }
    }
}

/// By what the phone joins a network.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PhoneKey {
    Open,
    /// A passphrase, as a pre-shared key.
    Wpa2(String),
    /// A passphrase, by SAE.
    Wpa3(String),
}

impl core::fmt::Debug for PhoneKey {
    /// Without the passphrase.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Open => "Open",
            Self::Wpa2(_) => "Wpa2",
            Self::Wpa3(_) => "Wpa3",
        })
    }
}

/// The two letters of a country, as the phone says them.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhoneCountry {
    pub code: String,
}

/// Whether the phone's radio hears a network of ours.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "hears", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PhoneHears {
    Nothing,
    It { frequency_mhz: u16, dbm: i16 },
}

/// Where the phone's Wi-Fi is.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "wifi", rename_all = "kebab-case", deny_unknown_fields)]
pub enum PhoneWifi {
    Off,
    /// On, and joined to nothing.
    Nowhere,
    /// Joined to a network that is not ours: which, nobody is told.
    Another,
    Ours(PhoneLink),
}

/// The phone's link to a network of ours, as the phone says it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhoneLink {
    pub ssid: String,
    /// None until DHCP gave one.
    pub address: Option<Ipv4Addr>,
    pub security: PhoneSecurity,
    pub frequency_mhz: u16,
}

/// How the phone's link is secured.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PhoneSecurity {
    Open,
    Wpa2,
    Wpa3,
    /// Android's own number of another kind.
    Other(u8),
}

/// A join that came to an address.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhoneJoined {
    pub link: PhoneLink,
    /// From the offer of the network until the phone had its address.
    pub took_ms: u64,
}

/// What the phone's system found of a name.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhoneFound {
    /// `None`: it knows no such host.
    pub address: Option<Ipv4Addr>,
}

/// The echoes that the phone sent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhoneEchoes {
    pub sent: u16,
    /// The time of each that was answered, in the order of the answers.
    pub answered_us: Vec<u32>,
}
