//! What a client asks of a radio of the laboratory's that joins an access point, and what it hears: the same words for
//! the laptop's ([`crate::laptop`]) and the router's ([`crate::router`]).

use core::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::router::RouterChannelWidth;

/// The access point to join and the address to have there.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StationProfile {
    pub ssid: String,
    pub passphrase: String,
    /// The identifier by which the network knows the password, with SAE alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_identifier: Option<String>,
    /// The primary channel of 2.4 GHz: it is looked for there alone.
    pub channel: u8,
    pub security: StationSecurity,
    pub address: StationAddress,
}

impl core::fmt::Debug for StationProfile {
    /// Without the passphrase.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            f,
            "StationProfile({}, {}, {:?}, {:?})",
            self.ssid, self.channel, self.security, self.address
        )
    }
}

/// The one way by which it joins: on a network of both, too.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StationSecurity {
    /// By a pre-shared key, with the protection of management frames where the network has it.
    Wpa2,
    /// By SAE, with that protection.
    Wpa3,
    /// The same, and it reads the elements of RSN overriding, where a network may have SAE alone.
    Wpa3Overriding,
}

/// Where its address is from.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StationAddress {
    /// The network's DHCP server, asked once: a lease is not renewed.
    Dhcp,
    /// `address` of a network of `prefix` bits, where the access point is `access_point`.
    Static {
        address: Ipv4Addr,
        prefix: u8,
        access_point: Ipv4Addr,
    },
}

/// A station that joined and has its address: the operation's output, one JSON value before `Ready`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StationJoined {
    pub address: Ipv4Addr,
    /// The access point's own, as the profile or its DHCP server says it.
    pub access_point: Ipv4Addr,
    pub width: RouterChannelWidth,
    /// Whether the two protect their management frames.
    pub management_protected: bool,
}

/// A station that left.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StationLeft {
    /// How often it joined: more than once where it lost the access point and found it again.
    pub joins: u32,
    /// The packets that its radio's interface sent and received from `Ready` on.
    pub sent: u64,
    pub received: u64,
}

/// The address by which the wired host reaches the access point that the router joined: every packet to it goes over
/// the router's radio, for no machine has it.
pub const ACCESS_POINT_OVER_THE_ROUTER: Ipv4Addr = Ipv4Addr::new(10, 231, 0, 2);
