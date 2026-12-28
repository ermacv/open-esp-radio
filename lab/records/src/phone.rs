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
    /// Join the network `ssid` by the phone's own Wi-Fi settings, with
    /// `passphrase`, or without one where the network is open, and wait for an
    /// address. The network is saved on the phone until it is forgotten, by
    /// [`Self::Forget`] or by the lease's end. Result: a [`PhoneJoined`].
    Join {
        ssid: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passphrase: Option<String>,
    },
    /// `count` pings from the phone to `address`, a second apart. Result: a
    /// [`PhoneEchoes`].
    Ping { address: Ipv4Addr, count: EchoCount },
    /// Forget the network `ssid`, which the phone was told to join. Result:
    /// null.
    Forget { ssid: String },
}

impl core::fmt::Debug for PhoneOperation {
    /// Without the passphrase.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::State => f.write_str("State"),
            Self::Join { ssid, .. } => write!(f, "Join({ssid})"),
            Self::Ping { address, count } => write!(f, "Ping({address}, {})", count.get()),
            Self::Forget { ssid } => write!(f, "Forget({ssid})"),
        }
    }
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
    /// From the last tap on the network until the phone had its address.
    pub took_ms: u64,
}

/// The echoes that the phone sent.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PhoneEchoes {
    pub sent: u16,
    /// The time of each that was answered, in the order of the answers.
    pub answered_us: Vec<u32>,
}
