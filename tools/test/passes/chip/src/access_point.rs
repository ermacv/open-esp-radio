//! The numbers of a port of an access point: the product's.

use oer_protocols_ieee80211_contracts_lower_mac::ChannelWidth;
use oer_protocols_ieee80211_core_datapath::engine::AccessPointLayout;

use crate::cases::PEERS;
use crate::cases::around::OWN;

/// The ring's descriptors, the staging places and a reserve of three.
pub(crate) const RING: usize = 32;
pub(crate) const STAGING: usize = 21;
pub(crate) const WINDOW: usize = STAGING - 1;
pub(crate) const RECEIVED: usize = 56;
/// Two aggregates and the engine's own.
pub(crate) const BUFFERS: usize = 72;
/// The places of a unit over several buffers.
pub(crate) const LONG: usize = 2;
pub(crate) const LONG_OCTETS: usize = 3_328;
/// The group's keys and the receive agreements, the bank's.
pub(crate) const GROUPS: usize = 1;
pub(crate) const AGREEMENTS: usize = 8;
pub(crate) type Layout = AccessPointLayout<{ PEERS - 1 }, GROUPS, AGREEMENTS>;
pub(crate) const WIDTH: ChannelWidth = ChannelWidth::Mhz20;
/// The addresses of a station, which nobody is here, and of the access point.
pub(crate) const STATION: [u8; 6] = [2, 0, 0, 0, 0, 3];
pub(crate) const ACCESS_POINT: [u8; 6] = OWN;
