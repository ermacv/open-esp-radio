//! The second router as an access point.

use core::net::Ipv4Addr;

use serde::{Deserialize, Serialize};

use crate::router::{RouterChannelWidth, RouterCoexistence, RouterSecurity};

/// The second router's own address in the network that it serves; the network is the 256 addresses about it.
pub const SECOND_ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 233, 0, 1);

/// The most that a way may be longer by.
pub const LONGEST_DELAY_MS: u16 = 200;

/// The network that it serves. The stand makes it an access point for as long as the operation goes on, the router's radio
/// silent meanwhile, and nothing of it is kept. Its stations have addresses of its own and reach this host alone.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecondServe {
    pub ssid: String,
    pub passphrase: String,
    /// One that the stand file allows the router.
    pub channel: u8,
    pub width: RouterChannelWidth,
    pub security: RouterSecurity,
    /// Heeded, it looks for others itself before it is 40 MHz wide, and remembers the width that it goes back to.
    pub coexistence: RouterCoexistence,
    /// What goes to its stations goes on so many milliseconds later, [`LONGEST_DELAY_MS`] at the most: a round trip is as much
    /// longer.
    pub delay_ms: u16,
}

/// How wide the network was as it came up, and as it was stopped.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecondServed {
    pub began: RouterChannelWidth,
    pub ended: RouterChannelWidth,
}

/// What the second router says of the network that it serves, as it is asked.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecondState {
    pub width: RouterChannelWidth,
    /// Each line of `iw … survey dump` for the channel in use, by its name: how long the radio was there, and how long the
    /// channel was busy meanwhile.
    pub channel: std::collections::BTreeMap<String, String>,
    pub stations: Vec<SecondStation>,
}

/// One of its stations.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SecondStation {
    pub mac: String,
    /// Each line of `iw … station dump`, by its name: what the driver knows of the station and counted of it.
    pub says: std::collections::BTreeMap<String, String>,
}
